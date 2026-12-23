//! Locate only empty, artifact-local HTML markers.
use html5ever::{QualName, local_name, ns, parse_fragment, tendril::TendrilSink};
use markup5ever_rcdom::{NodeData, RcDom};
use rustok_page_builder::forum_workspace_slot::{FORUM_WORKSPACE_ATTRIBUTE, ForumWorkspaceSlot};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ForumWorkspacePlan {
    pub workspace: bool,
    pub categories: bool,
    pub topics: bool,
    pub opening: bool,
    pub replies: bool,
    pub outline: bool,
    pub tags: bool,
}

impl ForumWorkspacePlan {
    pub fn any(self) -> bool {
        self.workspace
            || self.categories
            || self.topics
            || self.opening
            || self.replies
            || self.outline
            || self.tags
    }
}

pub fn has_forum_workspace_slot(markup: &str) -> bool {
    discover_forum_workspace_slots(markup).workspace
}

pub fn discover_forum_workspace_slots(markup: &str) -> ForumWorkspacePlan {
    let mut plan = ForumWorkspacePlan::default();
    if !markup.to_ascii_lowercase().contains(FORUM_WORKSPACE_ATTRIBUTE) {
        return plan;
    }
    let dom = parse_fragment(
        RcDom::default(),
        Default::default(),
        QualName::new(None, ns!(html), local_name!("div")),
        Vec::new(),
        true,
    )
    .one(markup);
    let mut pending = vec![dom.document];
    while let Some(node) = pending.pop() {
        if let NodeData::Element { name, attrs, .. } = &node.data {
            let attrs = attrs.borrow();
            let attr = |key: &str| {
                attrs
                    .iter()
                    .find(|a| {
                        let local: &str = a.name.local.as_ref();
                        a.name.ns == ns!() && local == key
                    })
                    .map(|a| a.value.as_ref())
            };
            if name.local == local_name!("template")
                || attr("data-fly-page-body").is_some()
                || attr("data-rustok-page-builder-storefront").is_some()
            {
                continue;
            }
            if name.ns == ns!(html)
                && name.local == local_name!("div")
                && let Some(slot) =
                    attr(FORUM_WORKSPACE_ATTRIBUTE).and_then(ForumWorkspaceSlot::from_marker)
                && super::published_slot::empty_slot(&node)
            {
                match slot {
                    ForumWorkspaceSlot::Workspace => plan.workspace = true,
                    ForumWorkspaceSlot::Categories => plan.categories = true,
                    ForumWorkspaceSlot::Topics => plan.topics = true,
                    ForumWorkspaceSlot::Opening => plan.opening = true,
                    ForumWorkspaceSlot::Replies => plan.replies = true,
                    ForumWorkspaceSlot::Outline => plan.outline = true,
                    ForumWorkspaceSlot::Tags => plan.tags = true,
                }
            }
        }
        pending.extend(node.children.borrow().iter().rev().cloned());
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_slots_are_detected_without_a_workspace_marker() {
        let plan = discover_forum_workspace_slots(
            r#"<div data-rustok-forum-workspace="categories-v1"></div>
               <div data-rustok-forum-workspace="topics-v1"></div>
               <div data-rustok-forum-workspace="topics-v1">occupied</div>"#,
        );
        assert_eq!(
            plan,
            ForumWorkspacePlan {
                workspace: false,
                categories: true,
                topics: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn thread_slots_are_independent() {
        let tags_only = discover_forum_workspace_slots(
            r#"<div data-rustok-forum-workspace="tags-v1"></div>"#,
        );
        assert!(tags_only.tags && !tags_only.workspace && tags_only.any());
        assert_eq!(
            discover_forum_workspace_slots(
                r#"<div data-rustok-forum-workspace="opening-v1"></div>
                   <div data-rustok-forum-workspace="replies-v1"></div>
                   <div data-rustok-forum-workspace="outline-v1"></div>
                   <div data-rustok-forum-workspace="tags-v1"></div>"#
            ),
            ForumWorkspacePlan {
                opening: true,
                replies: true,
                outline: true,
                tags: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn workspace_ignores_inert_nested_and_occupied_markers() {
        let invalid = r#"
            <!-- <div data-rustok-forum-workspace="v1"></div> -->
            <template><div data-rustok-forum-workspace="v1"></div></template>
            <section data-fly-page-body><div data-rustok-forum-workspace="v1"></div></section>
            <div data-rustok-forum-workspace="v1">Content</div>
            <div data-rustok-forum-workspace="v2"></div>
        "#;
        assert!(!has_forum_workspace_slot(invalid));
        assert!(has_forum_workspace_slot(&format!(
            "{invalid}<div data-rustok-forum-workspace='v1'> </div>"
        )));
    }
}
