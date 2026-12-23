#[cfg(test)]
mod tests {
    use crate::model::{RbacMutationScope, RbacRoleCreation, RbacRoleInfo};
    use uuid::Uuid;

    #[test]
    fn native_role_drafts_require_the_original_tenant_and_session() {
        let tenant = Uuid::from_u128(1);
        let session = Uuid::from_u128(2);
        let other = Uuid::from_u128(3);
        let scope = RbacMutationScope::Native {
            tenant_id: tenant,
            session_id: session,
        };
        assert!(scope.matches_native(tenant, session));
        assert!(!scope.matches_native(other, session));
        assert!(!scope.matches_native(tenant, other));
        assert!(!scope.matches_native(tenant, Uuid::nil()));
        assert!(!scope.matches_graphql(None, Some(session)));
    }

    #[test]
    fn graphql_role_drafts_require_the_original_session_and_routed_tenant() {
        let session = Uuid::from_u128(2);
        let scope = RbacMutationScope::Graphql {
            tenant_slug: Some("store".to_string()),
            session_id: session,
        };
        assert!(scope.matches_graphql(Some("store"), Some(session)));
        assert!(!scope.matches_graphql(Some("other"), Some(session)));
        assert!(!scope.matches_graphql(None, Some(session)));
        assert!(!scope.matches_graphql(Some("store"), None));
        assert!(!scope.matches_graphql(Some("store"), Some(Uuid::from_u128(3))));
        assert!(!scope.matches_native(Uuid::from_u128(1), session));
    }

    #[test]
    fn role_creation_uses_the_same_owner_input_in_both_transports() {
        let draft = RbacRoleCreation {
            name: "Support".to_string(),
            slug: "support".to_string(),
            description: None,
            permissions: vec!["users:read".to_string()],
        };
        assert_eq!(
            serde_json::to_value(draft).unwrap(),
            serde_json::json!({
                "name": "Support",
                "slug": "support",
                "description": null,
                "permissions": ["users:read"],
            })
        );
    }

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
        let target = crate::model::RbacRoleTarget {
            slug: role.slug.clone(),
            role_id: role.id.clone().unwrap(),
        };
        assert_eq!(target.confirm_update(role.clone()), Ok(role.clone()));
        assert!(
            RbacRoleInfo {
                is_system: true,
                ..role.clone()
            }
            .confirm_creation("editor")
            .is_err()
        );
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
                metadata_snapshot: " ".into(),
                ..role.clone()
            },
            RbacRoleInfo {
                id: Some(uuid::Uuid::nil().to_string()),
                ..role.clone()
            },
            RbacRoleInfo {
                inactive_permissions: vec!["users:read".into()],
                ..role
            },
        ] {
            assert!(missing.clone().confirm_creation("editor").is_err());
            assert!(target.confirm_update(missing).is_err());
        }
    }

    #[test]
    fn grant_receipts_match_the_requested_canonical_set() {
        use crate::model::{
            RbacGrantReplacement, RbacRoleCreation, RbacRoleDescriptionPatch, RbacRoleTarget,
            RbacRoleUpdate,
        };
        let role = RbacRoleInfo {
            id: Some("11111111-1111-4111-8111-111111111111".into()),
            grant_snapshot: "grants".into(),
            metadata_snapshot: "metadata".into(),
            slug: "editor".into(),
            display_name: "Editor".into(),
            description: None,
            is_system: false,
            permissions: vec!["users:manage".into(), "pages:read".into()],
            inactive_permissions: vec![],
        };
        let creation = RbacRoleCreation {
            name: "Editor".into(),
            slug: "editor".into(),
            description: None,
            permissions: vec!["pages:read".into(), "users:*".into(), "users:manage".into()],
        };
        assert_eq!(creation.confirm_receipt(role.clone()), Ok(role.clone()));
        let mut update = RbacRoleUpdate {
            target: RbacRoleTarget {
                role_id: role.id.clone().unwrap(),
                slug: role.slug.clone(),
            },
            name: None,
            description: RbacRoleDescriptionPatch::Keep,
            expected_metadata_snapshot: None,
            grants: Some(RbacGrantReplacement {
                permissions: vec![],
                expected_snapshot: "opened".into(),
            }),
        };
        assert!(update.confirm_receipt(role.clone()).is_err());
        update.grants = Some(RbacGrantReplacement {
            permissions: creation.permissions,
            expected_snapshot: "opened".into(),
        });
        assert_eq!(update.confirm_receipt(role.clone()), Ok(role.clone()));
        update.grants = None;
        assert_eq!(update.confirm_receipt(role.clone()), Ok(role));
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
