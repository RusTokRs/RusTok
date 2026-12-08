pub(super) const RBAC_ADMIN_BOOTSTRAP_QUERY: &str = r#"
query RbacAdminBootstrap {
  roles {
    id
    grantSnapshot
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

pub(super) const DELETE_ROLE_MUTATION: &str = r#"
mutation RbacAdminDeleteRole($slug: String!, $roleId: UUID!) {
  deleteRole(slug: $slug, roleId: $roleId) {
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
    pub(super) fn confirm(
        self,
        target: &crate::model::RbacRoleDeletionTarget,
    ) -> Result<(), String> {
        let receipt = self.delete_role;
        if receipt.success
            && receipt.slug.eq_ignore_ascii_case(target.slug.trim())
            && receipt.role_id.eq_ignore_ascii_case(&target.role_id)
        {
            Ok(())
        } else {
            Err("Role deletion was not confirmed for the requested identity".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DeleteRoleData;
    use crate::model::RbacRoleDeletionTarget;
    use serde_json::json;

    #[test]
    fn deletion_receipt_must_match_the_confirmed_role() {
        let target = RbacRoleDeletionTarget {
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
