//! Inert presentation slots for the published Blog section homepage.

pub const BLOG_EDITORIAL_ATTRIBUTE: &str = "data-rustok-blog-editorial";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlogEditorialSlot {
    Featured,
    Categories,
    Latest,
}

impl BlogEditorialSlot {
    pub const ALL: [Self; 3] = [Self::Featured, Self::Categories, Self::Latest];

    pub const fn marker(self) -> &'static str {
        match self {
            Self::Featured => "featured-v1",
            Self::Categories => "categories-v1",
            Self::Latest => "latest-v1",
        }
    }

    pub fn from_marker(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|slot| slot.marker() == value)
    }

    pub fn component(self, id: &str, name: &str) -> fly::ComponentNode {
        fly::ComponentNode::Object(Box::new(fly::ComponentObject {
            id: Some(id.to_owned()),
            component_type: Some("container".to_owned()),
            tag_name: Some("div".to_owned()),
            attributes: serde_json::Map::from_iter([(
                BLOG_EDITORIAL_ATTRIBUTE.to_owned(),
                serde_json::Value::String(self.marker().to_owned()),
            )]),
            extensions: serde_json::Map::from_iter([(
                "name".to_owned(),
                serde_json::Value::String(name.to_owned()),
            )]),
            ..Default::default()
        }))
    }
}
