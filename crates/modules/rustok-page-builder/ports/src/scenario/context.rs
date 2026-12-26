use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RuntimeContextScenario {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub context: Value,
    #[serde(flatten)]
    pub extensions: Map<String, Value>,
}

impl RuntimeContextScenario {
    pub fn new(id: impl Into<String>, label: impl Into<String>, context: Value) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            description: None,
            context,
            extensions: Map::new(),
        }
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}
