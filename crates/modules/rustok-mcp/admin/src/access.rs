use leptos::prelude::*;
use rustok_api::{Permission, has_effective_permission};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_current_user};

use crate::ui::McpAdmin;

fn can_manage_mcp(permissions: &[String]) -> bool {
    let effective = permissions
        .iter()
        .filter_map(|permission| permission.parse().ok())
        .collect::<Vec<Permission>>();
    has_effective_permission(&effective, &Permission::MCP_MANAGE)
}

/// MCP is a deployed capability, not a row in tenant module policy.
pub fn mcp_admin_nav(permissions: &[String]) -> Option<(&'static str, &'static str)> {
    can_manage_mcp(permissions).then_some(("/mcp", "MCP"))
}

#[component]
pub fn McpAdminRoute() -> impl IntoView {
    let auth = use_auth();
    let user = use_current_user();

    move || {
        let scope = auth.client_scope();
        if auth.is_loading().get() {
            return view! { <p role="status">"Loading MCP access…"</p> }.into_any();
        }
        let allowed = scope.is_ready()
            && user.with(|user| {
                user.as_ref()
                    .is_some_and(|user| can_manage_mcp(&user.permissions))
            });
        if allowed {
            view! { <McpAdmin /> }.into_any()
        } else {
            view! {
                <p role="alert">"MCP administration requires the MCP management capability."</p>
            }
            .into_any()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{can_manage_mcp, mcp_admin_nav};

    #[test]
    fn management_permission_controls_both_workspace_and_navigation() {
        for (permissions, allowed) in [
            (vec![], false),
            (vec!["mcp:read".to_owned()], false),
            (vec!["modules:manage".to_owned()], false),
            (vec!["invalid".to_owned(), "mcp:manage".to_owned()], true),
        ] {
            assert_eq!(can_manage_mcp(&permissions), allowed);
            assert_eq!(
                mcp_admin_nav(&permissions),
                allowed.then_some(("/mcp", "MCP"))
            );
        }
    }
}
