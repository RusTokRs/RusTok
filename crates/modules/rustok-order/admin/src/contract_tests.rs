#[cfg(test)]
mod tests {
    #[test]
    fn order_admin_operations_fence_auth_and_route() {
        let ui = include_str!("ui/leptos.rs");
        let helpers = include_str!("helpers.rs");
        let transport = include_str!("transport/graphql_adapter.rs");
        assert!(ui.contains("auth.client_scope_untracked() == scope"));
        assert!(ui.contains("result.me.id != actor.id"));
        assert!(ui.contains("tenant.as_deref() != Some(result.current_tenant.slug.as_str())"));
        assert_eq!(
            ui.matches("move |id| selection_is_current(generation, id)")
                .count(),
            4
        );
        assert!(ui.contains("route_generation.update"));
        assert!(ui.contains("if pending || !ready || query == attempted"));
        assert!(helpers.contains("if !selection_is_current(&order_id)"));
        assert!(helpers.contains("if !is_current()"));
        assert!(transport.contains("detail.order.tenant_id != tenant_id"));
        assert!(transport.contains("return Err(ApiError::Unauthorized)"));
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
