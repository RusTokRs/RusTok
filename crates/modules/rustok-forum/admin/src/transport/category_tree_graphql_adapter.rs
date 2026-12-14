use std::collections::HashSet;

use rustok_graphql::{GraphqlRequest, execute as execute_graphql, graphql_url};
use serde::{Deserialize, Serialize};

use crate::model::{CategoryTreeNode, CategoryTreeResponse};

use super::ApiError;

// Mirrors MAX_FORUM_CATEGORY_TREE_NODES and MAX_FORUM_CATEGORY_TREE_DEPTH in the owner.
// The owner crate is an SSR-only dependency, so the CSR GraphQL adapter keeps these
// wire-contract bounds locally and verifies the response before allocating the flat list.
const MAX_CATEGORY_TREE_NODES: u32 = 2048;
const MAX_CATEGORY_TREE_DEPTH: usize = 16;

#[derive(Debug, Deserialize)]
struct CategoryTreeData {
    #[serde(rename = "forumCategoryTree")]
    forum_category_tree: CategoryTreeResponse,
}

#[derive(Debug, Serialize)]
struct CategoryTreeVariables {
    locale: Option<String>,
}

pub async fn fetch_category_tree(
    token: Option<String>,
    tenant_slug: Option<String>,
    locale: String,
) -> Result<CategoryTreeResponse, ApiError> {
    let query = format!(
        "query ForumAdminCategoryTree($locale: String) {{ forumCategoryTree(locale: $locale) {{ total_nodes: totalNodes max_depth: maxDepth roots {{ {} }} }} }}",
        category_node_selection(MAX_CATEGORY_TREE_DEPTH)
    );
    let response: CategoryTreeData = execute_graphql(
        graphql_url().as_str(),
        GraphqlRequest::new(
            query,
            Some(CategoryTreeVariables {
                locale: Some(locale.clone()),
            }),
        ),
        token,
        tenant_slug,
        Some(locale),
    )
    .await
    .map_err(|error| error.to_string())?;

    let tree = response.forum_category_tree;
    validate_category_tree(&tree)?;
    Ok(tree)
}

fn validate_category_tree(tree: &CategoryTreeResponse) -> Result<(), ApiError> {
    if tree.total_nodes > MAX_CATEGORY_TREE_NODES
        || usize::from(tree.max_depth) > MAX_CATEGORY_TREE_DEPTH
    {
        return Err("Forum category tree returned invalid metadata".to_string());
    }

    let mut seen_ids = HashSet::with_capacity(tree.total_nodes as usize);
    let mut observed_count = 0_usize;
    let mut observed_max_depth = 0_u16;
    validate_category_nodes(
        &tree.roots,
        None,
        0,
        &mut seen_ids,
        &mut observed_count,
        &mut observed_max_depth,
    )?;

    if observed_count != tree.total_nodes as usize {
        return Err("Forum category tree is incomplete".to_string());
    }
    if observed_max_depth != tree.max_depth {
        return Err("Forum category tree depth is incomplete".to_string());
    }
    Ok(())
}

fn validate_category_nodes(
    nodes: &[CategoryTreeNode],
    expected_parent_id: Option<&str>,
    expected_depth: u16,
    seen_ids: &mut HashSet<String>,
    observed_count: &mut usize,
    observed_max_depth: &mut u16,
) -> Result<(), ApiError> {
    for node in nodes {
        if node.id.trim().is_empty() || !seen_ids.insert(node.id.clone()) {
            return Err(
                "Forum category tree contains an invalid or duplicate category identity"
                    .to_string(),
            );
        }
        if node.parent_id.as_deref() != expected_parent_id || node.depth != expected_depth {
            return Err("Forum category tree contains inconsistent hierarchy metadata".to_string());
        }

        *observed_count = (*observed_count)
            .checked_add(1)
            .ok_or_else(|| "Forum category tree node count overflowed".to_string())?;
        *observed_max_depth = (*observed_max_depth).max(node.depth);

        if usize::from(expected_depth) >= MAX_CATEGORY_TREE_DEPTH && !node.children.is_empty() {
            return Err("Forum category tree exceeds the queried depth".to_string());
        }
        validate_category_nodes(
            &node.children,
            Some(node.id.as_str()),
            expected_depth + 1,
            seen_ids,
            observed_count,
            observed_max_depth,
        )?;
    }
    Ok(())
}

fn category_node_selection(remaining_depth: usize) -> String {
    let fields = "id parent_id: parentId depth position requested_locale: requestedLocale effective_locale: effectiveLocale name slug description icon color moderated allows_topics: allowsTopics archived_at: archivedAt is_archived: isArchived topic_count: topicCount reply_count: replyCount";
    if remaining_depth == 0 {
        return fields.to_string();
    }
    format!(
        "{fields} children {{ {} }}",
        category_node_selection(remaining_depth - 1)
    )
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_CATEGORY_TREE_DEPTH, MAX_CATEGORY_TREE_NODES, category_node_selection,
        validate_category_tree,
    };
    use crate::model::{CategoryTreeNode, CategoryTreeResponse};

    fn node(
        id: &str,
        parent_id: Option<&str>,
        depth: u16,
        children: Vec<CategoryTreeNode>,
    ) -> CategoryTreeNode {
        CategoryTreeNode {
            id: id.to_string(),
            parent_id: parent_id.map(ToString::to_string),
            depth,
            position: 0,
            requested_locale: "en".to_string(),
            effective_locale: "en".to_string(),
            name: id.to_string(),
            slug: id.to_string(),
            description: None,
            icon: None,
            color: None,
            moderated: false,
            allows_topics: true,
            archived_at: None,
            is_archived: false,
            topic_count: 0,
            reply_count: 0,
            children,
        }
    }

    fn valid_tree() -> CategoryTreeResponse {
        let child = node("child", Some("root"), 1, Vec::new());
        let root = node("root", None, 0, vec![child]);
        CategoryTreeResponse {
            roots: vec![root],
            total_nodes: 2,
            max_depth: 1,
        }
    }

    #[test]
    fn category_tree_query_covers_owner_depth_bound() {
        let selection = category_node_selection(MAX_CATEGORY_TREE_DEPTH);
        assert_eq!(
            selection.matches("children {").count(),
            MAX_CATEGORY_TREE_DEPTH
        );
        assert!(selection.contains("archived_at: archivedAt"));
        assert!(selection.contains("allows_topics: allowsTopics"));
    }

    #[test]
    fn accepts_a_complete_tree_with_matching_owner_metadata() {
        validate_category_tree(&valid_tree()).expect("complete tree");
    }

    #[test]
    fn rejects_truncated_or_out_of_bounds_category_trees() {
        let mut incomplete = valid_tree();
        incomplete.total_nodes = 1;
        assert!(
            validate_category_tree(&incomplete)
                .expect_err("truncated tree")
                .contains("incomplete")
        );

        let mut wrong_depth = valid_tree();
        wrong_depth.max_depth = 0;
        assert!(
            validate_category_tree(&wrong_depth)
                .expect_err("wrong depth metadata")
                .contains("depth")
        );

        let mut too_deep = valid_tree();
        too_deep.max_depth = (MAX_CATEGORY_TREE_DEPTH + 1) as u16;
        assert!(
            validate_category_tree(&too_deep)
                .expect_err("owner depth bound")
                .contains("metadata")
        );

        let mut too_many = valid_tree();
        too_many.total_nodes = MAX_CATEGORY_TREE_NODES + 1;
        assert!(
            validate_category_tree(&too_many)
                .expect_err("owner node bound")
                .contains("metadata")
        );
    }

    #[test]
    fn rejects_duplicate_ids_and_broken_parent_edges() {
        let mut duplicate = valid_tree();
        duplicate.roots[0].children[0].id = "root".to_string();
        assert!(
            validate_category_tree(&duplicate)
                .expect_err("duplicate identity")
                .contains("duplicate")
        );

        let mut broken_parent = valid_tree();
        broken_parent.roots[0].children[0].parent_id = None;
        assert!(
            validate_category_tree(&broken_parent)
                .expect_err("broken parent edge")
                .contains("hierarchy")
        );
    }
}
