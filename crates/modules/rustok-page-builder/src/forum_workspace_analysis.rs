//! Native feature regression suite for the public artifact-local validator.
use rustok_page_builder_ports::forum_layout::{
    ForumLayoutIssue, ForumLayoutSurface, ForumWorkspacePlan,
};
use rustok_page_builder_ports::forum_workspace_analysis::{
    discover_forum_workspace_slots, has_forum_workspace_slot, validate_forum_layout,
};
use rustok_page_builder_ports::forum_workspace_slot::ForumWorkspaceSlot;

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
