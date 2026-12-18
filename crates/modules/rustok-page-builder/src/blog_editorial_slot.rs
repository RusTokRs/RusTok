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

    pub const fn default_title(self) -> &'static str {
        match self {
            Self::Featured => "Editor’s pick",
            Self::Categories => "Explore categories",
            Self::Latest => "Latest articles",
        }
    }

    /// One editable section definition for the starter and the Pages palette.
    /// Omit IDs for a palette block so Fly can allocate fresh component identities.
    pub fn section(self, id: Option<&str>, title: &str) -> fly::ComponentNode {
        use fly::{ComponentChildren, ComponentNode, ComponentObject};
        use serde_json::{Map, Value, json};

        let heading = ComponentNode::Object(Box::new(ComponentObject {
            id: id.map(|id| format!("{id}-title")),
            component_type: Some("heading".to_owned()),
            tag_name: Some("h2".to_owned()),
            style: Some(json!({ "font-size": "clamp(22px, 4vw, 34px)", "margin": "0 0 16px" })),
            extensions: Map::from_iter([("content".to_owned(), Value::String(title.to_owned()))]),
            ..Default::default()
        }));
        let slot = self.placeholder(id.map(|id| format!("{id}-data")), title);
        ComponentNode::Object(Box::new(ComponentObject {
            id: id.map(str::to_owned),
            component_type: Some("section".to_owned()),
            tag_name: Some("section".to_owned()),
            style: Some(json!({ "padding": "clamp(20px, 4vw, 52px) 0" })),
            extensions: Map::from_iter([("name".to_owned(), Value::String(title.to_owned()))]),
            components: ComponentChildren::Nodes(vec![heading, slot]),
            ..Default::default()
        }))
    }

    fn placeholder(self, id: Option<String>, name: &str) -> fly::ComponentNode {
        fly::ComponentNode::Object(Box::new(fly::ComponentObject {
            id,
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
