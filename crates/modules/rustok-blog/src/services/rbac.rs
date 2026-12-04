use uuid::Uuid;

use rustok_core::{PermissionScope, SecurityContext};

use rustok_api::{Action, Resource};

use crate::error::{BlogError, BlogResult};

pub(crate) fn enforce_scope(
    security: &SecurityContext,
    resource: Resource,
    action: Action,
) -> BlogResult<()> {
    if matches!(security.get_scope(resource, action), PermissionScope::None) {
        return Err(BlogError::forbidden("Permission denied"));
    }
    Ok(())
}

pub(crate) fn enforce_owned_scope(
    security: &SecurityContext,
    resource: Resource,
    action: Action,
    owner_id: Uuid,
) -> BlogResult<()> {
    if owner_id.is_nil() {
        return Err(BlogError::validation("Owner ID must not be nil"));
    }
    match security.get_scope(resource, action) {
        PermissionScope::All => Ok(()),
        PermissionScope::Own if security.user_id == Some(owner_id) => Ok(()),
        PermissionScope::Own | PermissionScope::None => {
            Err(BlogError::forbidden("Permission denied"))
        }
    }
}

pub(crate) fn enforce_create_author(
    security: &SecurityContext,
    resource: Resource,
    action: Action,
) -> BlogResult<Uuid> {
    match security.get_scope(resource, action) {
        PermissionScope::All | PermissionScope::Own => {
            let author_id = security.user_id.ok_or(BlogError::AuthorRequired)?;
            if author_id.is_nil() {
                return Err(BlogError::validation("Author ID must not be nil"));
            }
            Ok(author_id)
        }
        PermissionScope::None => Err(BlogError::forbidden("Permission denied")),
    }
}

/// Draft and archived posts require tenant-wide read permission. The canonical
/// role is descriptive only and cannot restore authority removed by OAuth
/// scopes or the request-effective permission snapshot.
pub(crate) fn can_read_non_public_posts(security: &SecurityContext) -> bool {
    matches!(
        security.get_scope(Resource::BlogPosts, Action::Read),
        PermissionScope::All
    ) && (!matches!(security.role, rustok_core::UserRole::Customer)
        || security
            .permissions()
            .contains(&rustok_api::Permission::BLOG_POSTS_MANAGE))
}

#[cfg(test)]
mod tests {
    use super::can_read_non_public_posts;
    use rustok_api::Permission;
    use rustok_core::{SecurityContext, UserRole};

    #[test]
    fn role_name_cannot_restore_non_public_post_access() {
        let restricted = SecurityContext::from_permissions(
            UserRole::Admin,
            Some(uuid::Uuid::new_v4()),
            Vec::<Permission>::new(),
        );
        assert!(!can_read_non_public_posts(&restricted));

        let tenant_wide = SecurityContext::from_permissions(
            UserRole::Manager,
            Some(uuid::Uuid::new_v4()),
            [Permission::BLOG_POSTS_READ],
        );
        assert!(can_read_non_public_posts(&tenant_wide));
    }

    #[test]
    fn explicit_blog_management_grant_does_not_depend_on_unrelated_permissions() {
        let managed = rustok_core::security_context_from_access_token(
            uuid::Uuid::new_v4(),
            "direct",
            &[Permission::BLOG_POSTS_MANAGE],
        );
        assert!(can_read_non_public_posts(&managed));

        let public_reader = rustok_core::security_context_from_access_token(
            uuid::Uuid::new_v4(),
            "direct",
            &[Permission::BLOG_POSTS_READ],
        );
        assert!(!can_read_non_public_posts(&public_reader));
    }
}
