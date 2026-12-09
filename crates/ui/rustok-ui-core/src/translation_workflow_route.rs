//! Shared route inputs for a non-mutating Translation workflow handoff.

use crate::{UiRouteContext, encode_ui_query_pairs};

pub const OWNER_QUERY: &str = "workflow_owner";
pub const KIND_QUERY: &str = "workflow_kind";
pub const RESOURCE_QUERY: &str = "workflow_resource";

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct TranslationWorkflowSeed {
    pub owner_slug: String,
    pub resource_kind: String,
    pub resource_id: String,
}

impl TranslationWorkflowSeed {
    /// This route only seeds the form. It does not authorize or execute a command.
    pub fn from_query(
        owner: Option<&str>,
        kind: Option<&str>,
        resource: Option<&str>,
    ) -> Option<Self> {
        fn accepted(value: &str, max: usize, with_colon: bool) -> bool {
            !value.is_empty()
                && value.len() <= max
                && value.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric()
                        || matches!(byte, b'-' | b'_' | b'.')
                        || (with_colon && byte == b':')
                })
        }
        let (owner, kind, resource) = (owner?, kind?, resource?);
        (accepted(owner, 96, false) && accepted(kind, 96, false) && accepted(resource, 191, true))
            .then(|| Self {
                owner_slug: owner.into(),
                resource_kind: kind.into(),
                resource_id: resource.into(),
            })
    }

    pub fn admin_href(&self, route: &UiRouteContext) -> Option<String> {
        Self::from_query(
            Some(&self.owner_slug),
            Some(&self.resource_kind),
            Some(&self.resource_id),
        )?;
        let query = encode_ui_query_pairs(&[
            ("tab", "workflow"),
            (OWNER_QUERY, &self.owner_slug),
            (KIND_QUERY, &self.resource_kind),
            (RESOURCE_QUERY, &self.resource_id),
        ]);
        Some(format!(
            "{}?{query}",
            route.admin_module_route_base("translation")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_link_is_complete_encoded_and_passive() {
        let target = TranslationWorkflowSeed::from_query(
            Some("channel"),
            Some("control_plane_copy"),
            Some("1:550e8400-e29b-41d4-a716-446655440000"),
        )
        .unwrap();
        assert_eq!(
            target.admin_href(&UiRouteContext::default()).as_deref(),
            Some(
                "/modules/translation?tab=workflow&workflow_owner=channel&workflow_kind=control_plane_copy&workflow_resource=1%3A550e8400-e29b-41d4-a716-446655440000"
            ),
        );
        assert!(TranslationWorkflowSeed::from_query(Some("channel"), None, Some("1:id")).is_none());
        assert!(
            TranslationWorkflowSeed::from_query(
                Some("channel"),
                Some("control_plane_copy"),
                Some("1:id&job=old")
            )
            .is_none()
        );
    }
}
