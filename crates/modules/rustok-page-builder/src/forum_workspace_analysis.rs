//! Inspect released, artifact-local Forum markers without reading Forum data.
use crate::forum_workspace_slot::{
    FORUM_WORKSPACE_ATTRIBUTE, ForumSlotPlacement, ForumWorkspaceSlot,
};
use html5ever::{QualName, local_name, ns, parse_fragment, tendril::TendrilSink};
use markup5ever_rcdom::{NodeData, RcDom};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ForumWorkspacePlan {
    pub workspace: bool,
    pub categories: bool,
    pub topics: bool,
    pub opening: bool,
    pub replies: bool,
    pub outline: bool,
    pub tags: bool,
    pub composer: bool,
    pub breadcrumbs: bool,
    pub actions: bool,
    pub new_topic: bool,
    pub listing_header: bool,
    pub feed_filters: bool,
    pub related_topics: bool,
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
            || self.composer
            || self.breadcrumbs
            || self.actions
            || self.new_topic
            || self.listing_header
            || self.feed_filters
            || self.related_topics
    }
}

impl ForumWorkspacePlan {
    fn contains(self, slot: ForumWorkspaceSlot) -> bool {
        match slot {
            ForumWorkspaceSlot::Workspace => self.workspace,
            ForumWorkspaceSlot::Categories => self.categories,
            ForumWorkspaceSlot::Topics => self.topics,
            ForumWorkspaceSlot::Opening => self.opening,
            ForumWorkspaceSlot::Replies => self.replies,
            ForumWorkspaceSlot::Outline => self.outline,
            ForumWorkspaceSlot::Tags => self.tags,
            ForumWorkspaceSlot::Composer => self.composer,
            ForumWorkspaceSlot::Breadcrumbs => self.breadcrumbs,
            ForumWorkspaceSlot::Actions => self.actions,
            ForumWorkspaceSlot::NewTopic => self.new_topic,
            ForumWorkspaceSlot::ListingHeader => self.listing_header,
            ForumWorkspaceSlot::FeedFilters => self.feed_filters,
            ForumWorkspaceSlot::RelatedTopics => self.related_topics,
        }
    }

    fn insert(&mut self, slot: ForumWorkspaceSlot) {
        match slot {
            ForumWorkspaceSlot::Workspace => self.workspace = true,
            ForumWorkspaceSlot::Categories => self.categories = true,
            ForumWorkspaceSlot::Topics => self.topics = true,
            ForumWorkspaceSlot::Opening => self.opening = true,
            ForumWorkspaceSlot::Replies => self.replies = true,
            ForumWorkspaceSlot::Outline => self.outline = true,
            ForumWorkspaceSlot::Tags => self.tags = true,
            ForumWorkspaceSlot::Composer => self.composer = true,
            ForumWorkspaceSlot::Breadcrumbs => self.breadcrumbs = true,
            ForumWorkspaceSlot::Actions => self.actions = true,
            ForumWorkspaceSlot::NewTopic => self.new_topic = true,
            ForumWorkspaceSlot::ListingHeader => self.listing_header = true,
            ForumWorkspaceSlot::FeedFilters => self.feed_filters = true,
            ForumWorkspaceSlot::RelatedTopics => self.related_topics = true,
        }
    }
}

/// All listing routes share the same compatible block set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForumLayoutSurface {
    Listing,
    Topic,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ForumLayoutIssue {
    #[error("Unknown Forum block marker")]
    UnknownMarker,
    #[error("Forum block {0:?} must be an empty HTML container")]
    InvalidElement(ForumWorkspaceSlot),
    #[error("Forum block {0:?} contains authored content; keep its marker empty")]
    Occupied(ForumWorkspaceSlot),
    #[error("Forum block {0:?} is present more than once")]
    Duplicate(ForumWorkspaceSlot),
    #[error("Forum block {0:?} is not supported on this forum page type")]
    WrongSurface(ForumWorkspaceSlot),
}

#[derive(Default)]
struct Inspection {
    plan: ForumWorkspacePlan,
    issue: Option<ForumLayoutIssue>,
}

pub fn has_forum_workspace_slot(markup: &str) -> bool {
    discover_forum_workspace_slots(markup).workspace
}

pub fn discover_forum_workspace_slots(markup: &str) -> ForumWorkspacePlan {
    inspect_forum_workspace_slots(markup).plan
}

/// Validate the exact released HTML at assignment and public layout read.
/// Runtime discovery remains tolerant for standalone artifact consumers.
pub fn validate_forum_layout(
    markup: &str,
    surface: ForumLayoutSurface,
) -> Result<(), ForumLayoutIssue> {
    let inspection = inspect_forum_workspace_slots(markup);
    if let Some(issue) = inspection.issue {
        return Err(issue);
    }
    for slot in ForumWorkspaceSlot::ALL {
        if !inspection.plan.contains(slot) {
            continue;
        }
        let allowed = match slot.placement() {
            ForumSlotPlacement::AnyForumPage => true,
            ForumSlotPlacement::Listing => surface == ForumLayoutSurface::Listing,
            ForumSlotPlacement::Topic => surface == ForumLayoutSurface::Topic,
        };
        if !allowed {
            return Err(ForumLayoutIssue::WrongSurface(slot));
        }
    }
    Ok(())
}

fn inspect_forum_workspace_slots(markup: &str) -> Inspection {
    let mut inspection = Inspection::default();
    if !markup
        .to_ascii_lowercase()
        .contains(FORUM_WORKSPACE_ATTRIBUTE)
    {
        return inspection;
    }
    let dom = parse_fragment(
        RcDom::default(),
        Default::default(),
        QualName::new(None, ns!(html), local_name!("div")),
        Vec::new(),
        true,
    )
    .one(markup);
    // RcDom destroys descendant child lists when a parent is dropped.
    // Keep the document root alive until traversal of all slots is complete.
    let mut pending = vec![dom.document.clone()];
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
            if let Some(marker) = attr(FORUM_WORKSPACE_ATTRIBUTE) {
                let issue = match ForumWorkspaceSlot::from_marker(marker) {
                    None => Some(ForumLayoutIssue::UnknownMarker),
                    Some(slot) if name.ns != ns!(html) || name.local != local_name!("div") => {
                        Some(ForumLayoutIssue::InvalidElement(slot))
                    }
                    Some(slot) if !crate::published_slot::empty_slot(&node) => {
                        Some(ForumLayoutIssue::Occupied(slot))
                    }
                    Some(slot) if inspection.plan.contains(slot) => {
                        Some(ForumLayoutIssue::Duplicate(slot))
                    }
                    Some(slot) => {
                        inspection.plan.insert(slot);
                        None
                    }
                };
                if inspection.issue.is_none() {
                    inspection.issue = issue;
                }
            }
        }
        pending.extend(node.children.borrow().iter().rev().cloned());
    }
    inspection
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_forum_block_has_a_complete_surface_and_marker_contract() {
        use ForumLayoutIssue as Issue;
        use ForumLayoutSurface as Surface;
        use ForumWorkspaceSlot as Slot;

        let matrix = [
            (Slot::Workspace, true, true),
            (Slot::Categories, true, false),
            (Slot::Topics, true, false),
            (Slot::Opening, false, true),
            (Slot::Replies, false, true),
            (Slot::Outline, false, true),
            (Slot::Tags, false, true),
            (Slot::Composer, false, true),
            (Slot::Breadcrumbs, true, true),
            (Slot::Actions, false, true),
            (Slot::NewTopic, true, false),
            (Slot::ListingHeader, true, false),
            (Slot::FeedFilters, true, false),
            (Slot::RelatedTopics, false, true),
        ];
        // Explicit matrix, not derived from placement(), so a changed rule
        // must be deliberately reflected in the independent contract.
        assert_eq!(matrix.map(|(slot, _, _)| slot), Slot::ALL);
        for (index, (slot, listing, topic)) in matrix.into_iter().enumerate() {
            let name = slot.marker();
            let empty =
                format!(r#"<div data-rustok-forum-workspace="{name}"> <!-- empty --> </div>"#);
            let occupied = format!(r#"<div data-rustok-forum-workspace="{name}">authored</div>"#);
            let wrong_element = format!(r#"<span data-rustok-forum-workspace="{name}"></span>"#);
            let duplicate = format!("{empty}{empty}");
            let plan = discover_forum_workspace_slots(&empty);
            let bits = [
                plan.workspace,
                plan.categories,
                plan.topics,
                plan.opening,
                plan.replies,
                plan.outline,
                plan.tags,
                plan.composer,
                plan.breadcrumbs,
                plan.actions,
                plan.new_topic,
                plan.listing_header,
                plan.feed_filters,
                plan.related_topics,
            ];
            assert_eq!(bits.iter().filter(|&&set| set).count(), 1, "{name}");
            assert!(bits[index], "{name}");
            assert_eq!(
                discover_forum_workspace_slots(&occupied),
                ForumWorkspacePlan::default(),
                "{name}"
            );
            assert_eq!(
                discover_forum_workspace_slots(&format!("<template>{empty}</template>")),
                ForumWorkspacePlan::default(),
                "{name}"
            );

            for (surface, allowed) in [(Surface::Listing, listing), (Surface::Topic, topic)] {
                let expected = if allowed {
                    Ok(())
                } else {
                    Err(Issue::WrongSurface(slot))
                };
                assert_eq!(validate_forum_layout(&empty, surface), expected, "{name}");
                assert_eq!(
                    validate_forum_layout(&duplicate, surface),
                    Err(Issue::Duplicate(slot)),
                    "{name}"
                );
                assert_eq!(
                    validate_forum_layout(&occupied, surface),
                    Err(Issue::Occupied(slot)),
                    "{name}"
                );
                assert_eq!(
                    validate_forum_layout(&wrong_element, surface),
                    Err(Issue::InvalidElement(slot)),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn strict_assignment_rejects_wrong_duplicate_and_occupied_slots() {
        use ForumLayoutIssue as Issue;
        use ForumLayoutSurface as Surface;
        let markup = |kind: &str| format!(r#"<div data-rustok-forum-workspace="{kind}"></div>"#);
        assert_eq!(
            validate_forum_layout(&markup("replies-v1"), Surface::Listing),
            Err(Issue::WrongSurface(ForumWorkspaceSlot::Replies))
        );
        assert!(validate_forum_layout(&markup("replies-v1"), Surface::Topic).is_ok());
        assert!(validate_forum_layout(&markup("composer-v1"), Surface::Topic).is_ok());
        assert!(validate_forum_layout(&markup("breadcrumbs-v1"), Surface::Listing).is_ok());
        assert!(validate_forum_layout(&markup("breadcrumbs-v1"), Surface::Topic).is_ok());
        assert!(validate_forum_layout(&markup("actions-v1"), Surface::Topic).is_ok());
        assert_eq!(
            validate_forum_layout(&markup("actions-v1"), Surface::Listing),
            Err(Issue::WrongSurface(ForumWorkspaceSlot::Actions))
        );
        assert_eq!(
            validate_forum_layout(&markup("composer-v1"), Surface::Listing),
            Err(Issue::WrongSurface(ForumWorkspaceSlot::Composer))
        );
        let duplicate = format!("{}{}", markup("topics-v1"), markup("topics-v1"));
        assert_eq!(
            validate_forum_layout(&duplicate, Surface::Listing),
            Err(Issue::Duplicate(ForumWorkspaceSlot::Topics))
        );
        assert!(discover_forum_workspace_slots(&duplicate).topics);
        assert_eq!(
            validate_forum_layout(
                r#"<div data-rustok-forum-workspace="tags-v1">occupied</div>"#,
                Surface::Topic
            ),
            Err(Issue::Occupied(ForumWorkspaceSlot::Tags))
        );
        assert!(validate_forum_layout("<h1>Decoration</h1>", Surface::Listing).is_ok());
        assert!(
            validate_forum_layout(
                r#"<template><div data-rustok-forum-workspace="replies-v1"></div></template>"#,
                Surface::Listing
            )
            .is_ok()
        );
    }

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
        let tags_only =
            discover_forum_workspace_slots(r#"<div data-rustok-forum-workspace="tags-v1"></div>"#);
        assert!(tags_only.tags && !tags_only.workspace && tags_only.any());
        let actions_only = discover_forum_workspace_slots(
            r#"<div data-rustok-forum-workspace="actions-v1"></div>"#,
        );
        assert!(actions_only.actions && !actions_only.workspace && actions_only.any());
        let composer_only = discover_forum_workspace_slots(
            r#"<div data-rustok-forum-workspace="composer-v1"></div>"#,
        );
        assert!(composer_only.composer && !composer_only.workspace && composer_only.any());
        let breadcrumbs_only = discover_forum_workspace_slots(
            r#"<div data-rustok-forum-workspace="breadcrumbs-v1"></div>"#,
        );
        assert!(
            breadcrumbs_only.breadcrumbs && !breadcrumbs_only.workspace && breadcrumbs_only.any()
        );
        assert_eq!(
            discover_forum_workspace_slots(
                r#"<div data-rustok-forum-workspace="opening-v1"></div>
                   <div data-rustok-forum-workspace="replies-v1"></div>
                   <div data-rustok-forum-workspace="outline-v1"></div>
                   <div data-rustok-forum-workspace="tags-v1"></div>
                   <div data-rustok-forum-workspace="composer-v1"></div>"#
            ),
            ForumWorkspacePlan {
                opening: true,
                replies: true,
                outline: true,
                tags: true,
                composer: true,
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
