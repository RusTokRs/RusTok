#[cfg(test)]
mod tests {
    use crate::model::RbacRoleInfo;

    #[test]
    fn creation_requires_the_requested_role_identity_and_both_snapshots() {
        let role = RbacRoleInfo {
            id: Some("11111111-1111-4111-8111-111111111111".to_string()),
            grant_snapshot: "grant-snapshot".to_string(),
            metadata_snapshot: "metadata-snapshot".to_string(),
            slug: "editor".to_string(),
            display_name: "Editor".to_string(),
            description: None,
            is_system: false,
            permissions: Vec::new(),
            inactive_permissions: Vec::new(),
        };
        assert_eq!(role.clone().confirm_creation(" EDITOR "), Ok(role.clone()));
        assert!(role.clone().confirm_creation("other").is_err());
        for missing in [
            RbacRoleInfo {
                id: None,
                ..role.clone()
            },
            RbacRoleInfo {
                grant_snapshot: String::new(),
                ..role.clone()
            },
            RbacRoleInfo {
                metadata_snapshot: String::new(),
                ..role
            },
        ] {
            assert!(missing.confirm_creation("editor").is_err());
        }
    }

    #[test]
    fn test_crate_api_compliance() {
        let api = include_str!("../CRATE_API.md");
        for section in [
            "## Platform Capability Bindings",
            "## Domain Collaborations",
            "## Public surface",
            "## Minimum Contract Set",
            "### Input DTOs/Commands",
            "### Domain Invariants",
            "### Events / Outbox Side Effects",
            "### Errors / Failure Codes",
        ] {
            assert!(
                api.contains(section),
                "CRATE_API.md must contain '{section}'"
            );
        }
    }
}
