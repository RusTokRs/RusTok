use std::collections::BTreeSet;

use rustok_api::{Permission, TenantRbacCatalog, TenantRbacPermission, TenantRbacRole};
use rustok_core::{Rbac, UserRole};
use uuid::Uuid;

/// Platform-default RBAC provider for the generic tenant catalog contract.
///
/// This publishes built-in role selection values (bootstrap defaults) and
/// the complete advertised static permission vocabulary. It is
/// intentionally not a view of tenant-persisted roles: the synchronous
/// catalog contract cannot read the database, so tenant state (including
/// custom roles) is exposed through the GraphQL `roles` query instead.
///
/// Consumers must treat this strictly as selection vocabulary. A role slug
/// listed here may have been edited or deleted in a tenant's database, and
/// `permission_slugs` are the seed defaults, not live grants. Authorization
/// decisions must always be resolved from the persisted relation graph (see
/// `RelationPermissionStore`); never authorize from catalog output.
#[derive(Clone, Default)]
pub struct BuiltinTenantRbacCatalog;

const ROLES: &[UserRole] = &[
    UserRole::SuperAdmin,
    UserRole::Admin,
    UserRole::Manager,
    UserRole::Customer,
];

impl TenantRbacCatalog for BuiltinTenantRbacCatalog {
    fn roles(&self, _tenant_id: Uuid) -> Vec<TenantRbacRole> {
        ROLES
            .iter()
            .map(|role| {
                let mut permission_slugs = Rbac::permissions_for_role(role)
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>();
                permission_slugs.sort();
                TenantRbacRole {
                    slug: role.to_string(),
                    display_name: role_display_name(role.clone()).to_string(),
                    permission_slugs,
                }
            })
            .collect()
    }

    fn permissions(&self, _tenant_id: Uuid) -> Vec<TenantRbacPermission> {
        let permission_slugs = Permission::CATALOG
            .iter()
            .map(ToString::to_string)
            .collect::<BTreeSet<_>>();
        permission_slugs
            .into_iter()
            .map(|slug| TenantRbacPermission {
                display_name: slug.replace(':', " / "),
                slug,
            })
            .collect()
    }
}

fn role_display_name(role: UserRole) -> &'static str {
    match role {
        UserRole::SuperAdmin => "Super Admin",
        UserRole::Admin => "Admin",
        UserRole::Manager => "Manager",
        UserRole::Customer => "Customer",
    }
}

#[cfg(test)]
mod tests {
    use rustok_api::TenantRbacCatalog;
    use uuid::Uuid;

    use super::BuiltinTenantRbacCatalog;

    #[test]
    fn selection_catalog_matches_static_vocabulary_and_contains_every_seed_grant() {
        let catalog = BuiltinTenantRbacCatalog;
        let tenant_id = Uuid::new_v4();
        let published: std::collections::BTreeSet<_> = catalog
            .permissions(tenant_id)
            .into_iter()
            .map(|permission| permission.slug)
            .collect();
        let expected: std::collections::BTreeSet<_> = rustok_api::Permission::CATALOG
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(published, expected);
        for role in catalog.roles(tenant_id) {
            assert!(
                role.permission_slugs
                    .iter()
                    .all(|slug| published.contains(slug))
            );
        }
        assert!(
            catalog
                .validate_assignment(tenant_id, &[], &["users:create".to_string()])
                .is_ok()
        );
        assert!(
            catalog
                .validate_assignment(tenant_id, &[], &["messages:run".to_string()])
                .is_err()
        );
    }

    #[test]
    fn catalog_exposes_roles_and_validates_only_published_assignment_values() {
        let catalog = BuiltinTenantRbacCatalog;
        let tenant_id = Uuid::new_v4();
        let roles = catalog.roles(tenant_id);
        let permissions = catalog.permissions(tenant_id);

        assert!(roles.iter().any(|role| role.slug == "admin"));
        assert!(
            permissions
                .iter()
                .any(|permission| permission.slug == "ai:providers:manage")
        );
        assert!(
            permissions
                .iter()
                .any(|permission| permission.slug == "forms:read")
        );
        assert!(
            permissions
                .iter()
                .any(|permission| permission.slug == "conversations:read")
        );
        assert!(
            catalog
                .validate_assignment(
                    tenant_id,
                    &["admin".to_string()],
                    &[
                        "ai:providers:manage".to_string(),
                        "forms:read".to_string(),
                        "conversations:read".to_string(),
                    ],
                )
                .is_ok()
        );
        assert!(
            catalog
                .validate_assignment(tenant_id, &["unknown".to_string()], &[])
                .is_err()
        );
    }
}
