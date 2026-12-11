pub(super) const RBAC_ADMIN_BOOTSTRAP_QUERY: &str = r#"
query RbacAdminBootstrap {
  rbacWriteCapabilities { manageRoleDefinitions assignUserRoles }
  rbacRoleAssignmentHistoryAllowed
  roles {
    id
    grantSnapshot
    metadataSnapshot
    slug
    displayName
    description
    isSystem
    permissions
    inactivePermissions
  }
  platformPermissions {
    id
    resource
    action
    description
    moduleSlug
    moduleStatus
  }
}
"#;

pub(super) const CREATE_ROLE_MUTATION: &str = r#"
mutation RbacAdminCreateRole($input: CreateRoleInput!) {
  createRole(input: $input) {
    success
    role {
      id
      grantSnapshot
      metadataSnapshot
      slug
      displayName
      description
      isSystem
      permissions
      inactivePermissions
    }
  }
}
"#;

pub(super) const UPDATE_ROLE_MUTATION: &str = r#"
mutation RbacAdminUpdateRole($input: UpdateRoleInput!) {
  updateRole(input: $input) {
    success
    role {
      id
      grantSnapshot
      metadataSnapshot
      slug
      displayName
      description
      isSystem
      permissions
      inactivePermissions
    }
  }
}
"#;

/// Build the same GraphQL patch for direct GraphQL and native Leptos calls.
pub(super) fn role_update_variables(update: &crate::model::RbacRoleUpdate) -> serde_json::Value {
    use crate::model::RbacRoleDescriptionPatch;
    use serde_json::{Value, json};

    let mut input = serde_json::Map::from_iter([
        ("slug".into(), json!(update.target.slug)),
        ("roleId".into(), json!(update.target.role_id)),
    ]);
    if let Some(name) = &update.name {
        input.insert("name".into(), json!(name));
    }
    match &update.description {
        RbacRoleDescriptionPatch::Keep => {}
        RbacRoleDescriptionPatch::Clear => {
            input.insert("description".into(), Value::Null);
        }
        RbacRoleDescriptionPatch::Set(description) => {
            input.insert("description".into(), json!(description));
        }
    }
    if let Some(snapshot) = &update.expected_metadata_snapshot {
        input.insert("expectedMetadataSnapshot".into(), json!(snapshot));
    }
    if let Some(grants) = &update.grants {
        input.insert("permissions".into(), json!(grants.permissions));
        input.insert(
            "expectedGrantSnapshot".into(),
            json!(grants.expected_snapshot),
        );
    }
    json!({ "input": input })
}

pub(super) const DELETE_ROLE_MUTATION: &str = r#"
mutation RbacAdminDeleteRole(
  $slug: String!, $roleId: UUID!, $expectedGrantSnapshot: String!, $expectedMetadataSnapshot: String!
) {
  deleteRole(slug: $slug, roleId: $roleId,
    expectedGrantSnapshot: $expectedGrantSnapshot, expectedMetadataSnapshot: $expectedMetadataSnapshot) {
    success
    roleId
    slug
  }
}
"#;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DeleteRoleData {
    delete_role: DeleteRoleReceipt,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteRoleReceipt {
    success: bool,
    slug: String,
    role_id: String,
}

impl DeleteRoleData {
    pub(super) fn confirm(self, target: &crate::model::RbacRoleTarget) -> Result<(), String> {
        let receipt = self.delete_role;
        if receipt.success && target.matches(&receipt.role_id, &receipt.slug) {
            Ok(())
        } else {
            Err("Role deletion was not confirmed for the requested identity".to_string())
        }
    }
}

pub(super) const ASSIGN_USER_ROLE_MUTATION: &str = r#"
mutation RbacAdminAssignUserRole($input: AssignUserRoleInput!) {
  assignUserRole(input: $input) { success userId roleId role }
}
"#;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AssignUserRoleData {
    assign_user_role: AssignUserRoleReceipt,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssignUserRoleReceipt {
    success: bool,
    user_id: uuid::Uuid,
    role_id: uuid::Uuid,
    role: String,
}

impl AssignUserRoleData {
    pub(super) fn confirm(self, intent: &crate::model::RbacRoleAssignment) -> Result<(), String> {
        let receipt = self.assign_user_role;
        if receipt.success
            && receipt.user_id == intent.user_id
            && receipt.role_id == intent.role_id
            && receipt.role == intent.role_slug
        {
            Ok(())
        } else {
            Err("Role assignment was not confirmed for the requested user and role".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AssignUserRoleData, DeleteRoleData, role_update_variables};
    use crate::core::build_role_update;
    use crate::model::{RbacRoleDeletion, RbacRoleInfo, RbacRoleTarget, RbacRoleUpdate};
    use serde_json::json;

    #[test]
    fn role_assignment_requires_exact_owner_receipt() {
        let intent = crate::model::RbacRoleAssignment {
            user_id: uuid::Uuid::from_u128(1),
            role_id: uuid::Uuid::from_u128(2),
            role_slug: "support".to_string(),
        };
        let receipt = json!({ "assignUserRole": {
            "success": true, "userId": intent.user_id, "roleId": intent.role_id, "role": "support"
        } });
        let confirmed: AssignUserRoleData = serde_json::from_value(receipt.clone()).unwrap();
        assert!(confirmed.confirm(&intent).is_ok());
        for (field, value) in [
            ("success", json!(false)),
            ("userId", json!(uuid::Uuid::from_u128(3))),
            ("roleId", json!(uuid::Uuid::from_u128(3))),
            ("role", json!("other")),
        ] {
            let mut mismatched = receipt.clone();
            mismatched["assignUserRole"][field] = value;
            let response: AssignUserRoleData = serde_json::from_value(mismatched).unwrap();
            assert!(response.confirm(&intent).is_err());
        }
    }

    #[test]
    fn role_update_preserves_patch_presence_through_native_command_and_graphql() {
        let role = RbacRoleInfo {
            id: Some("11111111-1111-4111-8111-111111111111".to_string()),
            slug: "manager".to_string(),
            grant_snapshot: "11111111-1111-4111-8111-111111111111:7".to_string(),
            metadata_snapshot: "opened-metadata".to_string(),
            display_name: "Менеджер".to_string(),
            description: Some("Operations".to_string()),
            is_system: true,
            permissions: vec!["users:read".to_string()],
            inactive_permissions: Vec::new(),
        };
        let build = |name: &str, description: Option<&str>, grants: &[String]| {
            build_role_update(&role, name, description, grants).expect("persisted role")
        };
        let no_edit = build("Менеджер", Some("Operations"), &role.permissions);
        assert!(!no_edit.has_changes());

        for (command, patch) in [
            (
                build("Менеджер", Some("Operations"), &[]),
                json!({"permissions": [], "expectedGrantSnapshot": role.grant_snapshot}),
            ),
            (
                build("Операции", Some("Operations"), &role.permissions),
                json!({"name": "Операции", "expectedMetadataSnapshot": "opened-metadata"}),
            ),
            (
                build("Менеджер", None, &role.permissions),
                json!({"description": null, "expectedMetadataSnapshot": "opened-metadata"}),
            ),
            (
                build("Менеджер", Some("New copy"), &role.permissions),
                json!({"description": "New copy", "expectedMetadataSnapshot": "opened-metadata"}),
            ),
        ] {
            assert!(command.has_changes());
            let mut expected = json!({"slug": role.slug, "roleId": role.id});
            for (key, value) in patch.as_object().expect("patch") {
                expected[key] = value.clone();
            }

            let native: RbacRoleUpdate = serde_json::from_value(
                serde_json::to_value(&command).expect("serialize native command"),
            )
            .expect("deserialize native command");
            assert_eq!(role_update_variables(&command), json!({"input": expected}));
            assert_eq!(role_update_variables(&native), json!({"input": expected}));
        }
    }

    #[test]
    fn deletion_command_serializes_the_confirmed_role_snapshots_for_both_transports() {
        let role = RbacRoleInfo {
            id: Some("11111111-1111-4111-8111-111111111111".to_string()),
            grant_snapshot: "opened-grants".to_string(),
            metadata_snapshot: "opened-metadata".to_string(),
            slug: "editor".to_string(),
            display_name: "Editor".to_string(),
            description: None,
            is_system: false,
            permissions: Vec::new(),
            inactive_permissions: Vec::new(),
        };
        let confirmation = RbacRoleDeletion::from_role(role).expect("persisted editable role");
        let wire = serde_json::to_value(&confirmation).expect("serialize confirmed role");
        assert_eq!(
            wire,
            json!({
                "roleId": "11111111-1111-4111-8111-111111111111",
                "slug": "editor",
                "expectedGrantSnapshot": "opened-grants",
                "expectedMetadataSnapshot": "opened-metadata",
            })
        );
        let native: RbacRoleDeletion =
            serde_json::from_value(wire.clone()).expect("native command");
        assert_eq!(serde_json::to_value(native).unwrap(), wire);
    }

    #[test]
    fn deletion_receipt_must_match_the_confirmed_role() {
        let target = RbacRoleTarget {
            slug: "editor".to_string(),
            role_id: "11111111-1111-4111-8111-111111111111".to_string(),
        };
        for (success, slug, id, accepted) in [
            (true, target.slug.as_str(), target.role_id.as_str(), true),
            (false, target.slug.as_str(), target.role_id.as_str(), false),
            (true, "other", target.role_id.as_str(), false),
            (
                true,
                target.slug.as_str(),
                "22222222-2222-4222-8222-222222222222",
                false,
            ),
        ] {
            let receipt: DeleteRoleData = serde_json::from_value(json!({
                "deleteRole": { "success": success, "slug": slug, "roleId": id },
            }))
            .expect("well-formed deletion result");
            assert_eq!(receipt.confirm(&target).is_ok(), accepted);
        }
    }
}

pub const ASSIGNABLE_ROLES_QUERY: &str = r#"
query AssignableUserRoles($userId: UUID!) {
    assignableUserRoles(userId: $userId) { id slug displayName }
}
"#;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssignableRolesData {
    pub assignable_user_roles: Vec<crate::model::AssignableRole>,
}

pub(super) const ROLE_ASSIGNMENT_HISTORY_QUERY: &str = r#"
query RbacRoleAssignmentHistory(
  $after: String, $userId: UUID, $actorId: UUID,
  $occurredFrom: NaiveDate, $occurredThrough: NaiveDate
) {
  rbacRoleAssignmentHistory(
    after: $after, userId: $userId, actorId: $actorId,
    occurredFrom: $occurredFrom, occurredThrough: $occurredThrough
  ) {
    items { cursor actorId userId occurredAt previousRoles { id slug } assignedRole { id slug } }
    nextAfter
  }
}
"#;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RoleAssignmentHistoryData {
    pub rbac_role_assignment_history: crate::model::RoleAssignmentHistoryPage,
}
