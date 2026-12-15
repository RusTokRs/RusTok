use crate::error::{NavigationError, NavigationResult};
use rustok_api::{Action, Resource};
use rustok_core::{PermissionScope, SecurityContext};

pub(crate) fn enforce_scope(
    security: &SecurityContext,
    resource: Resource,
    action: Action,
) -> NavigationResult<()> {
    // Storefront menu snapshots are public after tenant and channel admission.
    // Do not widen the shared public permission set or enable any write.
    if security.is_public_read() && resource == Resource::Navigation && action == Action::Read {
        return Ok(());
    }
    if matches!(security.get_scope(resource, action), PermissionScope::None) {
        return Err(NavigationError::forbidden("Permission denied"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_menu_context_allows_only_the_navigation_read_action() {
        let security = SecurityContext::public_read();
        assert!(enforce_scope(&security, Resource::Navigation, Action::Read).is_ok());
        for action in [Action::Create, Action::Update, Action::Delete] {
            assert!(enforce_scope(&security, Resource::Navigation, action).is_err());
        }
    }
}
