const SOURCE: &str = include_str!("../src/transport/native_server_adapter.rs");

#[test]
fn every_channel_admin_permission_check_is_bound_to_the_resolved_tenant() {
    let scoped_calls = SOURCE
        .matches("ensure_manage_permission(&auth, tenant.id)?;")
        .count();
    let auth_extracts = SOURCE
        .matches("leptos_axum::extract::<AuthContext>()")
        .count();
    let tenant_extracts = SOURCE
        .matches("leptos_axum::extract::<TenantContext>()")
        .count();

    assert_eq!(
        scoped_calls, 21,
        "all native channel admin endpoints must use the scoped guard"
    );
    assert_eq!(
        auth_extracts, scoped_calls,
        "every authenticated endpoint must apply the guard"
    );
    assert_eq!(
        tenant_extracts, scoped_calls,
        "every routed tenant must be bound to authenticated authority"
    );
    assert!(!SOURCE.contains("ensure_manage_permission(&auth.permissions)?;"));
    // Totals alone can conceal a missing guard in one function and a duplicate
    // in another. Verify admission within each individual server endpoint.
    let endpoints = SOURCE.split("#[server").skip(1).collect::<Vec<_>>();
    assert_eq!(endpoints.len(), scoped_calls);
    for endpoint in endpoints {
        assert_eq!(
            endpoint
                .matches("ensure_manage_permission(&auth, tenant.id)?;")
                .count(),
            1,
            "each endpoint must apply its own scoped guard: {}",
            endpoint.lines().next().unwrap_or_default()
        );
        assert_eq!(
            endpoint
                .matches("leptos_axum::extract::<AuthContext>()")
                .count(),
            1
        );
        assert_eq!(
            endpoint
                .matches("leptos_axum::extract::<TenantContext>()")
                .count(),
            1
        );
    }
}

#[test]
fn tenant_equality_is_checked_before_permission_admission() {
    let helper_start = SOURCE
        .find("fn ensure_manage_permission(")
        .expect("scoped permission helper must exist");
    let helper_end = SOURCE[helper_start..]
        .find("\n}\n\n#[cfg(feature = \"ssr\")]\nfn map_storage_error")
        .map(|offset| helper_start + offset)
        .expect("scoped permission helper must remain isolated");
    let helper = &SOURCE[helper_start..helper_end];

    let auth_nil_check = helper
        .find("auth.tenant_id.is_nil()")
        .expect("auth tenant nil guard must be checked");
    let resolved_nil_check = helper
        .find("resolved_tenant_id.is_nil()")
        .expect("resolved tenant nil guard must be checked");
    let tenant_check = helper
        .find("auth.tenant_id != resolved_tenant_id")
        .expect("tenant equality must be checked");
    let user_nil_check = helper
        .find("auth.user_id.is_nil()")
        .expect("user nil guard must be checked");
    let permission_check = helper
        .find("has_any_effective_permission(")
        .expect("permission admission must remain");

    assert!(
        auth_nil_check < permission_check
            && resolved_nil_check < permission_check
            && tenant_check < permission_check
            && user_nil_check < permission_check,
        "tenant and user boundary guards must precede permission admission"
    );
    assert!(helper.contains("Channel admin access is denied"));
    assert!(helper.contains("channel.admin_tenant_scope_mismatch"));
    assert!(helper.contains("auth_tenant_id = %auth.tenant_id"));
    assert!(helper.contains("resolved_tenant_id = %resolved_tenant_id"));
}
