use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rustok_api::locale::normalize_locale_code;
use rustok_api::{PLATFORM_FALLBACK_LOCALE, StorageScope};
use sea_orm::{ColumnTrait, DatabaseConnection, QueryFilter, QuerySelect};
use uuid::Uuid;

use crate::dto::{
    CategoryBreadcrumb, CategoryTreeNode, CategoryTreeQuery, CategoryTreeResponse,
    MAX_FORUM_CATEGORY_TREE_DEPTH, MAX_FORUM_CATEGORY_TREE_NODES,
};
use crate::entities::{forum_category, forum_category_lifecycle};
use crate::error::{ForumError, ForumResult};
use crate::ports::taxonomy::{
    ForumTaxonomyCategorySnapshot, ForumTaxonomyPort, NoopForumTaxonomyPort,
};
use crate::services::category_policy::CategoryTopicPolicyService;
use crate::services::subscription::SubscriptionService;

struct BoundTaxonomyCategory {
    requested_locale: String,
    effective_locale: String,
    available_locales: Vec<String>,
    name: String,
    slug: String,
    description: Option<String>,
    parent_id: Option<Uuid>,
    position: i32,
    icon: Option<String>,
    color: Option<String>,
    image_media_id: Option<Uuid>,
    cover_media_id: Option<Uuid>,
}

/// CAT-5 tree adapter: Taxonomy owns canonical copy, hierarchy and presentation;
/// Forum retains lifecycle, policy, counters and viewer-specific state.
pub(super) struct CategoryTaxonomyTreeReadService {
    db: DatabaseConnection,
    port: Arc<dyn ForumTaxonomyPort>,
    publication: Option<rustok_api::SiteLocaleAdmission>,
}

impl CategoryTaxonomyTreeReadService {
    pub(super) fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            port: Arc::new(NoopForumTaxonomyPort),
            publication: None,
        }
    }

    pub(super) fn with_publication_locales(
        mut self,
        policy: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> Self {
        self.publication = policy.cloned();
        self
    }

    pub(super) fn with_port(mut self, port: Arc<dyn ForumTaxonomyPort>) -> Self {
        self.port = port;
        self
    }

    pub(super) async fn read_with_hidden_categories(
        &self,
        storage: StorageScope,
        query: CategoryTreeQuery,
        hidden_category_ids: &[Uuid],
        user_id: Option<Uuid>,
    ) -> ForumResult<CategoryTreeResponse> {
        let requested_locale =
            normalize_locale(query.locale.as_deref().unwrap_or(PLATFORM_FALLBACK_LOCALE))?;
        let fallback_locale = query
            .fallback_locale
            .as_deref()
            .map(normalize_locale)
            .transpose()?;

        let mut categories = storage
            .rows::<forum_category::Entity>()
            .limit(MAX_FORUM_CATEGORY_TREE_NODES + 1)
            .all(&self.db)
            .await?;
        if categories.len() > MAX_FORUM_CATEGORY_TREE_NODES as usize {
            return Err(ForumError::Validation(format!(
                "Forum category tree exceeds the bounded limit of {MAX_FORUM_CATEGORY_TREE_NODES} nodes"
            )));
        }
        if categories.is_empty() {
            return Ok(CategoryTreeResponse {
                roots: Vec::new(),
                total_nodes: 0,
                max_depth: 0,
            });
        }

        let category_ids = categories
            .iter()
            .map(|category| category.id)
            .collect::<Vec<_>>();
        let (canonical, parents) = self
            .load_bound_categories(
                storage,
                &category_ids,
                &requested_locale,
                fallback_locale.as_deref(),
            )
            .await?;

        let subscriptions = SubscriptionService::new(self.db.clone())
            .category_subscription_flags(storage, &category_ids, user_id)
            .await?;
        let topic_policy_flags = CategoryTopicPolicyService::new(self.db.clone())
            .flags_for_categories(storage, &category_ids)
            .await?;
        let lifecycle_by_category = storage
            .rows::<forum_category_lifecycle::Entity>()
            .filter(forum_category_lifecycle::Column::CategoryId.is_in(category_ids.clone()))
            .all(&self.db)
            .await?
            .into_iter()
            .map(|lifecycle| (lifecycle.category_id, lifecycle))
            .collect::<HashMap<_, _>>();

        // Validate lifecycle and hierarchy over ALL identities, not just
        // the localized subset; hidden translations must not mask corruption.
        for (id, parent) in &parents {
            if parent.is_some_and(|parent| lifecycle_by_category.contains_key(&parent))
                && !lifecycle_by_category.contains_key(id)
            {
                return Err(ForumError::Validation(
                    "Forum category tree contains an active child beneath an archived parent"
                        .to_string(),
                ));
            }
        }
        if self.publication.is_some() {
            categories.retain(|category| {
                let mut cursor = Some(category.id);
                while let Some(id) = cursor {
                    if !canonical.contains_key(&id) {
                        return false;
                    }
                    // Complete acyclic parent projection was checked before filtering.
                    cursor = parents.get(&id).copied().flatten();
                }
                true
            });
        }
        if categories.is_empty() {
            return Ok(CategoryTreeResponse {
                roots: Vec::new(),
                total_nodes: 0,
                max_depth: 0,
            });
        }
        categories.sort_by_key(|category| {
            // INVARIANT: categories are bounded by load_bound_categories for all category_ids.
            let projected = canonical
                .get(&category.id)
                .expect("canonical projection cardinality checked before tree sort");
            (projected.parent_id, projected.position, category.id)
        });

        let mut nodes = HashMap::<Uuid, CategoryTreeNode>::with_capacity(categories.len());
        let mut children_by_parent = HashMap::<Option<Uuid>, Vec<Uuid>>::new();
        for category in categories {
            let projected = canonical.get(&category.id).ok_or_else(|| {
                ForumError::Validation(format!(
                    "Forum category {} has no canonical Taxonomy Category projection",
                    category.id
                ))
            })?;
            let lifecycle = lifecycle_by_category.get(&category.id);
            let node = CategoryTreeNode {
                id: category.id,
                parent_id: projected.parent_id,
                depth: 0,
                position: projected.position,
                requested_locale: projected.requested_locale.clone(),
                effective_locale: projected.effective_locale.clone(),
                available_locales: projected.available_locales.clone(),
                name: projected.name.clone(),
                slug: projected.slug.clone(),
                description: projected.description.clone(),
                icon: projected.icon.clone(),
                color: projected.color.clone(),
                image_media_id: projected.image_media_id,
                cover_media_id: projected.cover_media_id,
                moderated: category.moderated,
                allows_topics: topic_policy_flags
                    .get(&category.id)
                    .copied()
                    .unwrap_or(true)
                    && lifecycle.is_none(),
                archived_at: lifecycle.map(|value| value.archived_at.to_rfc3339()),
                is_archived: lifecycle.is_some(),
                topic_count: category.topic_count,
                reply_count: category.reply_count,
                is_subscribed: subscriptions.get(&category.id).copied().unwrap_or(false),
                has_children: false,
                children_count: 0,
                breadcrumbs: Vec::new(),
                children: Vec::new(),
            };
            children_by_parent
                .entry(node.parent_id)
                .or_default()
                .push(node.id);
            nodes.insert(node.id, node);
        }

        for node in nodes.values() {
            if let Some(parent_id) = node.parent_id {
                let parent = nodes.get(&parent_id).ok_or_else(|| {
                    ForumError::Validation(format!(
                        "Taxonomy-backed Forum category tree references missing bound parent {parent_id} for category {}",
                        node.id
                    ))
                })?;
                if parent.is_archived && !node.is_archived {
                    return Err(ForumError::Validation(
                        "Forum category tree contains an active child beneath an archived parent"
                            .to_string(),
                    ));
                }
            }
        }

        let root_ids = children_by_parent.get(&None).cloned().unwrap_or_default();
        if root_ids.is_empty() {
            return Err(ForumError::Validation(
                "Taxonomy-backed Forum category tree contains no root category".to_string(),
            ));
        }

        let mut visited = HashSet::with_capacity(nodes.len());
        let mut active_path = HashSet::new();
        let mut observed_max_depth = 0usize;
        let mut ctx = CategoryTreeBuildContext {
            nodes: &nodes,
            children_by_parent: &children_by_parent,
            active_path: &mut active_path,
            visited: &mut visited,
            observed_max_depth: &mut observed_max_depth,
        };
        let mut roots = Vec::with_capacity(root_ids.len());
        for root_id in root_ids {
            roots.push(build_node(root_id, 0, &[], &mut ctx)?);
        }
        if visited.len() != nodes.len() {
            return Err(ForumError::Validation(
                "Taxonomy-backed Forum category tree contains a cycle or disconnected hierarchy"
                    .to_string(),
            ));
        }

        let hidden = hidden_category_ids.iter().copied().collect::<HashSet<_>>();
        let (total_nodes, max_depth) = retain_visible_nodes(&mut roots, &hidden);
        Ok(CategoryTreeResponse {
            roots,
            total_nodes,
            max_depth,
        })
    }

    async fn load_bound_categories(
        &self,
        storage: StorageScope,
        forum_category_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> ForumResult<(
        HashMap<Uuid, BoundTaxonomyCategory>,
        HashMap<Uuid, Option<Uuid>>,
    )> {
        let projected = crate::services::category::taxonomy_read::load_category_projections(
            self.port.as_ref(),
            &self.db,
            storage,
            forum_category_ids,
            locale,
            fallback_locale,
            self.publication.as_ref(),
        )
        .await?;
        let parents = if self.publication.is_some() {
            // Selected copy may be absent. Authoritative membership and
            // parent identity still come from the full Taxonomy graph.
            self.port
                .load_category_parents((&self.db).into(), storage.for_adapter(), forum_category_ids)
                .await?
        } else {
            projected
                .iter()
                .map(|(id, category)| (*id, category.parent_id))
                .collect()
        };
        crate::services::category_hierarchy::validate_category_parent_projection(
            forum_category_ids,
            &parents,
        )?;
        let mut result = HashMap::with_capacity(projected.len());
        for (id, category) in projected {
            if parents.get(&id).copied() != Some(category.parent_id) {
                return Err(ForumError::Validation(
                    "Forum Category tree canonical parent changed between projections".into(),
                ));
            }
            result.insert(id, bind_owner_projection(&category, category.parent_id));
        }
        Ok((result, parents))
    }
}

fn bind_owner_projection(
    category: &ForumTaxonomyCategorySnapshot,
    parent_id: Option<Uuid>,
) -> BoundTaxonomyCategory {
    BoundTaxonomyCategory {
        requested_locale: category.requested_locale.clone(),
        effective_locale: category.effective_locale.clone(),
        available_locales: category.available_locales.clone(),
        name: category.name.clone(),
        slug: category.slug.clone(),
        description: category.description.clone(),
        parent_id,
        position: category.position,
        icon: category.icon_key.clone(),
        color: category.color.clone(),
        image_media_id: category.image_media_id,
        cover_media_id: category.cover_media_id,
    }
}

struct CategoryTreeBuildContext<'a> {
    nodes: &'a HashMap<Uuid, CategoryTreeNode>,
    children_by_parent: &'a HashMap<Option<Uuid>, Vec<Uuid>>,
    active_path: &'a mut HashSet<Uuid>,
    visited: &'a mut HashSet<Uuid>,
    observed_max_depth: &'a mut usize,
}

fn build_node(
    category_id: Uuid,
    depth: usize,
    parent_breadcrumbs: &[CategoryBreadcrumb],
    ctx: &mut CategoryTreeBuildContext<'_>,
) -> ForumResult<CategoryTreeNode> {
    if depth > MAX_FORUM_CATEGORY_TREE_DEPTH {
        return Err(ForumError::Validation(format!(
            "Forum category tree exceeds the maximum depth of {MAX_FORUM_CATEGORY_TREE_DEPTH}"
        )));
    }
    if !ctx.active_path.insert(category_id) {
        return Err(ForumError::Validation(
            "Taxonomy-backed Forum category tree contains a hierarchy cycle".to_string(),
        ));
    }
    if !ctx.visited.insert(category_id) {
        ctx.active_path.remove(&category_id);
        return Err(ForumError::Validation(
            "Taxonomy-backed Forum category tree contains a category more than once".to_string(),
        ));
    }

    let mut node = ctx.nodes.get(&category_id).cloned().ok_or_else(|| {
        ForumError::Validation(format!(
            "Taxonomy-backed Forum category tree references missing category {category_id}"
        ))
    })?;
    node.depth = depth as u16;
    *ctx.observed_max_depth = (*ctx.observed_max_depth).max(depth);

    let mut breadcrumbs = parent_breadcrumbs.to_vec();
    breadcrumbs.push(CategoryBreadcrumb {
        id: node.id,
        name: node.name.clone(),
        slug: node.slug.clone(),
    });
    node.breadcrumbs = breadcrumbs.clone();

    let child_ids = ctx
        .children_by_parent
        .get(&Some(category_id))
        .cloned()
        .unwrap_or_default();
    node.children_count = child_ids.len() as u32;
    node.has_children = !child_ids.is_empty();
    node.children = child_ids
        .into_iter()
        .map(|child_id| build_node(child_id, depth + 1, &breadcrumbs, ctx))
        .collect::<ForumResult<Vec<_>>>()?;

    ctx.active_path.remove(&category_id);
    Ok(node)
}

fn retain_visible_nodes(nodes: &mut Vec<CategoryTreeNode>, hidden: &HashSet<Uuid>) -> (u32, u16) {
    nodes.retain(|node| !hidden.contains(&node.id));

    let mut total_nodes = 0u32;
    let mut max_depth = 0u16;
    for node in nodes {
        let (child_total, child_max_depth) = retain_visible_nodes(&mut node.children, hidden);
        node.children_count = node.children.len() as u32;
        node.has_children = !node.children.is_empty();
        total_nodes = total_nodes.saturating_add(1).saturating_add(child_total);
        max_depth = max_depth.max(node.depth).max(child_max_depth);
    }
    (total_nodes, max_depth)
}

fn normalize_locale(locale: &str) -> ForumResult<String> {
    normalize_locale_code(locale)
        .ok_or_else(|| ForumError::Validation("Invalid locale".to_string()))
}
