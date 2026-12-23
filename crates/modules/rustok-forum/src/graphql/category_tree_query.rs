use std::{
    collections::HashMap,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use async_graphql::{Context, Object, Result, SimpleObject};
use prometheus::{IntCounterVec, Opts};
use rustok_api::Permission;
use rustok_api::{
    RequestContext, TenantContext,
    graphql::{require_module_enabled, resolve_graphql_locale},
};
use rustok_telemetry::metrics;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    CategoryBreadcrumb, CategoryTreeNode, CategoryTreeQuery, ForumCategoryReadOperation,
    ForumCategoryReadTransport, MAX_FORUM_CATEGORY_TREE_NODES, category_read_audience_port_context,
};

use crate::category_images::ForumCategoryImages;
use super::ForumGraphqlRuntimeData;

const MODULE_SLUG: &str = "forum";
const CATEGORY_TREE_LOCALE_OUTCOME_EXACT: &str = "exact";
const CATEGORY_TREE_LOCALE_OUTCOME_FALLBACK: &str = "fallback";
const CATEGORY_TREE_LOCALE_OUTCOME_MISSING: &str = "missing";

static FORUM_GRAPHQL_CATEGORY_TREE_LOCALE_RESOLUTION_TOTAL: OnceLock<IntCounterVec> =
    OnceLock::new();
static FORUM_GRAPHQL_CATEGORY_TREE_LOCALE_RESOLUTION_REGISTERED: AtomicBool =
    AtomicBool::new(false);

#[derive(Default)]
pub(crate) struct ForumCategoryTreeQuery;

#[Object]
impl ForumCategoryTreeQuery {
    async fn forum_category_tree(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
        locale: Option<String>,
        fallback_locale: Option<String>,
    ) -> Result<GqlForumCategoryTree> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_CATEGORIES_LIST],
            "Permission denied: forum_categories:list required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = super::resolve_tenant_scope(tenant, tenant_id)?;
        let requested_locale = resolve_graphql_locale(ctx, locale.as_deref());
        let fallback_locale = fallback_locale.unwrap_or_else(|| tenant.default_locale.clone());
        let audience_context = category_read_audience_port_context(
            ForumCategoryReadTransport::Graphql,
            ForumCategoryReadOperation::CategoryTree,
            tenant_id,
            auth,
            ctx.data_opt::<RequestContext>(),
            requested_locale.as_str(),
        )?;
        let runtime = ctx
            .data_opt::<ForumGraphqlRuntimeData>()
            .cloned()
            .unwrap_or_default();

        let started_at = Instant::now();
        let tree = runtime
            .category_audience_read_service(db.clone())
            .tree_authenticated_owner_visible_with_audience_context(
                tenant_id,
                rustok_core::SecurityContext::from_permission_snapshot(
                    Some(auth.user_id),
                    &auth.permissions,
                ),
                audience_context,
                CategoryTreeQuery {
                    locale: Some(requested_locale),
                    fallback_locale: Some(fallback_locale),
                },
            )
            .await?;

        metrics::record_read_path_query(
            "graphql",
            "forum.category_tree",
            "exact_category_audience_owner",
            started_at.elapsed().as_secs_f64(),
            tree.total_nodes as u64,
        );
        metrics::record_read_path_budget(
            "graphql",
            "forum.category_tree",
            None,
            MAX_FORUM_CATEGORY_TREE_NODES,
            tree.total_nodes as usize,
        );
        observe_category_tree_locale_resolution(&tree.roots);

        Ok(tree.into())
    }
}

fn category_tree_locale_resolution_outcome(
    requested_locale: &str,
    effective_locale: &str,
    available_locale_count: usize,
) -> &'static str {
    if available_locale_count == 0 {
        CATEGORY_TREE_LOCALE_OUTCOME_MISSING
    } else if requested_locale == effective_locale {
        CATEGORY_TREE_LOCALE_OUTCOME_EXACT
    } else {
        CATEGORY_TREE_LOCALE_OUTCOME_FALLBACK
    }
}

fn forum_graphql_category_tree_locale_resolution_counter() -> Option<&'static IntCounterVec> {
    let counter = FORUM_GRAPHQL_CATEGORY_TREE_LOCALE_RESOLUTION_TOTAL.get_or_init(|| {
        IntCounterVec::new(
            Opts::new(
                "rustok_forum_graphql_category_tree_locale_resolution_total",
                "Forum GraphQL category-tree nodes by fixed locale resolution outcome",
            ),
            &["outcome"],
        )
        // INVARIANT: valid alphanumeric metric name and label names.
        .expect("Forum GraphQL category-tree locale metric descriptor must be valid")
    });

    if FORUM_GRAPHQL_CATEGORY_TREE_LOCALE_RESOLUTION_REGISTERED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
        && rustok_telemetry::register_runtime_collector(Box::new(counter.clone())).is_err()
    {
        FORUM_GRAPHQL_CATEGORY_TREE_LOCALE_RESOLUTION_REGISTERED.store(false, Ordering::Release);
        return None;
    }

    Some(counter)
}

fn observe_category_tree_locale_resolution(nodes: &[CategoryTreeNode]) {
    let Some(counter) = forum_graphql_category_tree_locale_resolution_counter() else {
        return;
    };

    observe_category_tree_locale_resolution_with_counter(counter, nodes);
}

fn observe_category_tree_locale_resolution_with_counter(
    counter: &IntCounterVec,
    nodes: &[CategoryTreeNode],
) {
    for node in nodes {
        let outcome = category_tree_locale_resolution_outcome(
            &node.requested_locale,
            &node.effective_locale,
            node.available_locales.len(),
        );
        counter.with_label_values(&[outcome]).inc();
        observe_category_tree_locale_resolution_with_counter(counter, &node.children);
    }
}

#[derive(SimpleObject)]
pub struct GqlForumCategoryBreadcrumb {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
}

#[derive(SimpleObject)]
pub struct GqlForumCategoryTreeNode {
    pub id: Uuid,
    pub parent_id: Option<Uuid>,
    pub depth: i32,
    pub position: i32,
    pub requested_locale: String,
    pub effective_locale: String,
    pub available_locales: Vec<String>,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub image_url: Option<String>,
    pub cover_url: Option<String>,
    pub moderated: bool,
    pub allows_topics: bool,
    pub archived_at: Option<String>,
    pub is_archived: bool,
    pub topic_count: i32,
    pub reply_count: i32,
    pub is_subscribed: bool,
    pub has_children: bool,
    pub children_count: i32,
    pub breadcrumbs: Vec<GqlForumCategoryBreadcrumb>,
    pub children: Vec<GqlForumCategoryTreeNode>,
}

#[derive(SimpleObject)]
pub struct GqlForumCategoryTree {
    pub roots: Vec<GqlForumCategoryTreeNode>,
    pub total_nodes: i32,
    pub max_depth: i32,
}

impl From<CategoryBreadcrumb> for GqlForumCategoryBreadcrumb {
    fn from(value: CategoryBreadcrumb) -> Self {
        Self {
            id: value.id,
            name: value.name,
            slug: value.slug,
        }
    }
}

impl From<CategoryTreeNode> for GqlForumCategoryTreeNode {
    fn from(value: CategoryTreeNode) -> Self {
        Self {
            id: value.id,
            parent_id: value.parent_id,
            depth: i32::from(value.depth),
            position: value.position,
            requested_locale: value.requested_locale,
            effective_locale: value.effective_locale,
            available_locales: value.available_locales,
            name: value.name,
            slug: value.slug,
            description: value.description,
            icon: value.icon,
            color: value.color,
            image_url: None,
            cover_url: None,
            moderated: value.moderated,
            allows_topics: value.allows_topics,
            archived_at: value.archived_at,
            is_archived: value.is_archived,
            topic_count: value.topic_count,
            reply_count: value.reply_count,
            is_subscribed: value.is_subscribed,
            has_children: value.has_children,
            children_count: value.children_count as i32,
            breadcrumbs: value.breadcrumbs.into_iter().map(Into::into).collect(),
            children: value.children.into_iter().map(Into::into).collect(),
        }
    }
}

impl GqlForumCategoryTree {
    pub(crate) fn with_images(
        mut self,
        mut images: HashMap<Uuid, ForumCategoryImages>,
    ) -> Self {
        fn apply(
            nodes: &mut [GqlForumCategoryTreeNode],
            images: &mut HashMap<Uuid, ForumCategoryImages>,
        ) {
            for node in nodes {
                if let Some(presentation) = images.remove(&node.id) {
                    node.image_url = presentation.image_url;
                    node.cover_url = presentation.cover_url;
                }
                apply(&mut node.children, images);
            }
        }
        apply(&mut self.roots, &mut images);
        self
    }
}

impl From<crate::CategoryTreeResponse> for GqlForumCategoryTree {
    fn from(value: crate::CategoryTreeResponse) -> Self {
        Self {
            roots: value.roots.into_iter().map(Into::into).collect(),
            total_nodes: value.total_nodes as i32,
            max_depth: i32::from(value.max_depth),
        }
    }
}

#[cfg(test)]
mod tests {
    use async_graphql::{EmptyMutation, EmptySubscription, Schema};

    use crate::graphql::ForumQuery;

    use super::{
        CATEGORY_TREE_LOCALE_OUTCOME_EXACT, CATEGORY_TREE_LOCALE_OUTCOME_FALLBACK,
        CATEGORY_TREE_LOCALE_OUTCOME_MISSING, category_tree_locale_resolution_outcome,
    };

    #[test]
    fn schema_exposes_recursive_forum_category_tree() {
        let schema =
            Schema::build(ForumQuery::default(), EmptyMutation, EmptySubscription).finish();
        let sdl = schema.sdl();

        assert!(sdl.contains("forumCategoryTree"));
        assert!(sdl.contains("type GqlForumCategoryTree"));
        assert!(sdl.contains("type GqlForumCategoryTreeNode"));
        assert!(sdl.contains("allowsTopics: Boolean!"));
        assert!(sdl.contains("archivedAt: String"));
        assert!(sdl.contains("isArchived: Boolean!"));
        assert!(sdl.contains("children: [GqlForumCategoryTreeNode!]!"));
        assert!(sdl.contains("breadcrumbs: [GqlForumCategoryBreadcrumb!]!"));
    }

    #[test]
    fn category_tree_locale_outcomes_are_fixed_and_hide_locale_values() {
        assert_eq!(
            category_tree_locale_resolution_outcome("ru", "ru", 1),
            CATEGORY_TREE_LOCALE_OUTCOME_EXACT
        );
        assert_eq!(
            category_tree_locale_resolution_outcome("tenant-secret", "different-secret", 2),
            CATEGORY_TREE_LOCALE_OUTCOME_FALLBACK
        );
        assert_eq!(
            category_tree_locale_resolution_outcome("tenant-secret", "tenant-secret", 0),
            CATEGORY_TREE_LOCALE_OUTCOME_MISSING
        );
    }
}
