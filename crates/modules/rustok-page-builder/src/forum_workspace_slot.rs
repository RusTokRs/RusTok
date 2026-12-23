//! Inert route-bound Forum workspace slot. No Forum records or credentials.
pub const FORUM_WORKSPACE_ATTRIBUTE: &str = "data-rustok-forum-workspace";
pub const FORUM_WORKSPACE_MARKER: &str = "v1";

pub fn forum_workspace_component() -> fly::ComponentNode {
    fly::ComponentNode::Object(Box::new(fly::ComponentObject {
        component_type: Some("container".to_owned()),
        tag_name: Some("div".to_owned()),
        attributes: serde_json::Map::from_iter([(
            FORUM_WORKSPACE_ATTRIBUTE.to_owned(),
            serde_json::Value::String(FORUM_WORKSPACE_MARKER.to_owned()),
        )]),
        ..Default::default()
    }))
}
