//! Browser layout snapshot shared by grid adapters.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Column preferences for a single table. Includes every known column ID in
/// `order` so newly declared columns can keep their defaults on restore.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct GridLayout {
    pub order: Vec<String>,
    pub hidden: Vec<String>,
    pub widths: BTreeMap<String, u32>,
}

/// The caller provides a table identity scoped to the effective user and tenant.
pub fn grid_layout_storage_key(key: &str) -> Option<String> {
    (!key.trim().is_empty()).then(|| format!("rustok-grid:layout:{key}"))
}
