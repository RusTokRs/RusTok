#[cfg(test)]
mod tests {
    #[test]
    fn private_order_reads_use_scoped_auth_and_the_selected_owner() {
        let ui = include_str!("ui/leptos.rs");
        let native = include_str!("transport/native_server_adapter/server_functions.rs");
        let graphql = include_str!("transport/graphql_adapter.rs");
        assert!(ui.contains("auth.client_scope_untracked() == scope"));
        assert!(ui.contains("ScopedOrderView auth=auth.clone() scope=scope"));
        assert!(ui.contains("ScopedOrdersHistoryView auth=auth.clone() scope=scope"));
        assert!(ui.contains("id == current_id"));
        assert!(ui.contains("query == history_query.get()"));
        assert!(native.contains("shared_get::<CommerceOrderReadRuntime>()"));
        assert!(native.contains("auth.tenant_id != tenant.id"));
        assert!(native.contains("customer_id: Some(customer_id)"));
        assert!(native.contains("order.customer_id != Some(customer_id)"));
        assert_eq!(
            native
                .matches("client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient")
                .count(),
            2
        );
        assert!(!native.contains("graphql_adapter::fetch_storefront_order"));
        let reads = graphql
            .split("pub(super) async fn fetch_storefront_order(")
            .nth(1)
            .unwrap();
        assert!(!reads.contains("configured_tenant_slug()"));
        assert!(reads.contains("token,\n        tenant,"));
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
