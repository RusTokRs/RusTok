//! Inert route-bound Forum slots. No Forum records or credentials.
pub const FORUM_WORKSPACE_ATTRIBUTE: &str = "data-rustok-forum-workspace";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForumWorkspaceSlot {
    Workspace,
    Categories,
    Topics,
    Opening,
    Replies,
    Outline,
    Tags,
}

impl ForumWorkspaceSlot {
    pub const ALL: [Self; 7] = [
        Self::Workspace,
        Self::Categories,
        Self::Topics,
        Self::Opening,
        Self::Replies,
        Self::Outline,
        Self::Tags,
    ];

    pub const fn marker(self) -> &'static str {
        match self {
            Self::Workspace => "v1",
            Self::Categories => "categories-v1",
            Self::Topics => "topics-v1",
            Self::Opening => "opening-v1",
            Self::Replies => "replies-v1",
            Self::Outline => "outline-v1",
            Self::Tags => "tags-v1",
        }
    }

    pub fn from_marker(marker: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|slot| slot.marker() == marker)
    }

    pub fn component(self) -> fly::ComponentNode {
        fly::ComponentNode::Object(Box::new(fly::ComponentObject {
            component_type: Some("container".to_owned()),
            tag_name: Some("div".to_owned()),
            attributes: serde_json::Map::from_iter([(
                FORUM_WORKSPACE_ATTRIBUTE.to_owned(),
                serde_json::Value::String(self.marker().to_owned()),
            )]),
            ..Default::default()
        }))
    }
}
