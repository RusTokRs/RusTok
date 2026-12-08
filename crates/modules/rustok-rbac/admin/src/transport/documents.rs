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
mutation RbacAdminDeleteRole($slug: String!) {
  deleteRole(slug: $slug) {
    success
    slug
  }
}
"#;
