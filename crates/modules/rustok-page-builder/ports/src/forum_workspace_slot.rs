//! Inert route-bound Forum slots. No Forum records or credentials.
pub const FORUM_WORKSPACE_ATTRIBUTE: &str = "data-rustok-forum-workspace";

/// The page family on which a Forum block may be placed. This is an authoring
/// hint as well as the published-layout validation contract.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForumSlotPlacement {
    AnyForumPage,
    Listing,
    Topic,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForumWorkspaceSlot {
    Workspace,
    Categories,
    Topics,
    Opening,
    Replies,
    Outline,
    Tags,
    Composer,
    Breadcrumbs,
    Actions,
    NewTopic,
    ListingHeader,
    FeedFilters,
    RelatedTopics,
}

impl ForumWorkspaceSlot {
    pub const ALL: [Self; 14] = [
        Self::Workspace,
        Self::Categories,
        Self::Topics,
        Self::Opening,
        Self::Replies,
        Self::Outline,
        Self::Tags,
        Self::Composer,
        Self::Breadcrumbs,
        Self::Actions,
        Self::NewTopic,
        Self::ListingHeader,
        Self::FeedFilters,
        Self::RelatedTopics,
    ];

    pub const fn placement(self) -> ForumSlotPlacement {
        match self {
            Self::Workspace | Self::Breadcrumbs => ForumSlotPlacement::AnyForumPage,
            Self::Categories
            | Self::Topics
            | Self::NewTopic
            | Self::ListingHeader
            | Self::FeedFilters => ForumSlotPlacement::Listing,
            Self::Opening
            | Self::Replies
            | Self::Outline
            | Self::Tags
            | Self::Composer
            | Self::Actions
            | Self::RelatedTopics => ForumSlotPlacement::Topic,
        }
    }

    pub const fn marker(self) -> &'static str {
        match self {
            Self::Workspace => "v1",
            Self::Categories => "categories-v1",
            Self::Topics => "topics-v1",
            Self::Opening => "opening-v1",
            Self::Replies => "replies-v1",
            Self::Outline => "outline-v1",
            Self::Tags => "tags-v1",
            Self::Composer => "composer-v1",
            Self::Breadcrumbs => "breadcrumbs-v1",
            Self::Actions => "actions-v1",
            Self::NewTopic => "new-topic-v1",
            Self::ListingHeader => "listing-header-v1",
            Self::FeedFilters => "feed-filters-v1",
            Self::RelatedTopics => "related-topics-v1",
        }
    }

    pub fn from_marker(marker: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|slot| slot.marker() == marker)
    }

    pub const fn default_title(self) -> &'static str {
        match self {
            Self::Workspace => "Live Forum workspace",
            Self::Categories => "Forum category directory",
            Self::Topics => "Forum topic feed",
            Self::Opening => "Forum opening post",
            Self::Replies => "Forum replies",
            Self::Outline => "Forum topic contents",
            Self::Tags => "Forum topic tags",
            Self::Composer => "Forum reply composer",
            Self::Breadcrumbs => "Forum breadcrumbs",
            Self::Actions => "Forum topic actions",
            Self::NewTopic => "Forum new topic composer",
            Self::ListingHeader => "Forum listing header",
            Self::FeedFilters => "Forum feed filters",
            Self::RelatedTopics => "Other topics in this category",
        }
    }

    pub fn component(self) -> fly::ComponentNode {
        self.component_with_name(self.default_title())
    }

    pub fn component_with_name(self, name: &str) -> fly::ComponentNode {
        self.named_component(Some(name))
    }

    /// Existing authoring sessions may still hold the former unnamed block.
    /// It has the same delivery marker and can remain usable without rewriting a draft.
    pub fn matches_registered_component(self, component: &fly::ComponentNode, label: &str) -> bool {
        component == &self.component_with_name(label)
            || component == &self.component()
            || component == &self.named_component(None)
    }

    fn named_component(self, name: Option<&str>) -> fly::ComponentNode {
        fly::ComponentNode::Object(Box::new(fly::ComponentObject {
            component_type: Some("container".to_owned()),
            tag_name: Some("div".to_owned()),
            attributes: serde_json::Map::from_iter([(
                FORUM_WORKSPACE_ATTRIBUTE.to_owned(),
                serde_json::Value::String(self.marker().to_owned()),
            )]),
            extensions: name
                .map(|name| {
                    serde_json::Map::from_iter([(
                        "name".to_owned(),
                        serde_json::Value::String(name.to_owned()),
                    )])
                })
                .unwrap_or_default(),
            ..Default::default()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_placement_is_defined_for_every_forum_slot() {
        use ForumSlotPlacement as Placement;
        use ForumWorkspaceSlot as Slot;

        assert_eq!(Slot::Workspace.placement(), Placement::AnyForumPage);
        assert_eq!(Slot::Breadcrumbs.placement(), Placement::AnyForumPage);
        for slot in [
            Slot::Categories,
            Slot::Topics,
            Slot::NewTopic,
            Slot::ListingHeader,
            Slot::FeedFilters,
        ] {
            assert_eq!(slot.placement(), Placement::Listing);
        }
        for slot in [
            Slot::Opening,
            Slot::Replies,
            Slot::Outline,
            Slot::Tags,
            Slot::Composer,
            Slot::Actions,
            Slot::RelatedTopics,
        ] {
            assert_eq!(slot.placement(), Placement::Topic);
        }
    }

    #[test]
    fn localized_and_legacy_slots_keep_their_exact_marker() {
        for slot in ForumWorkspaceSlot::ALL {
            let named = slot.component_with_name("Localized");
            assert!(slot.matches_registered_component(&named, "Localized"));
            assert!(slot.matches_registered_component(&slot.named_component(None), ""));
            if slot != ForumWorkspaceSlot::Workspace {
                assert!(!slot.matches_registered_component(
                    &ForumWorkspaceSlot::Workspace.component(),
                    "Other",
                ));
            }
            let encoded = serde_json::to_value(named).unwrap();
            assert_eq!(encoded["name"], "Localized");
            assert_eq!(
                encoded["attributes"][FORUM_WORKSPACE_ATTRIBUTE],
                slot.marker()
            );
        }
    }
}
