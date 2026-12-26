//! Portable inspection projection. Actual markup inspection and owner authorization are distinct.
use crate::forum_workspace_slot::{ForumSlotPlacement, ForumWorkspaceSlot};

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
    pub fn contains(self, slot: ForumWorkspaceSlot) -> bool {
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

    pub fn insert(&mut self, slot: ForumWorkspaceSlot) {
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

impl ForumWorkspacePlan {
    /// Check route placement of a discovered plan. This cannot establish that
    /// the input HTML contained unique, empty, valid markers or grant Forum access.
    pub fn validate_surface(self, surface: ForumLayoutSurface) -> Result<(), ForumLayoutIssue> {
        for slot in ForumWorkspaceSlot::ALL {
            if !self.contains(slot) {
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
}
