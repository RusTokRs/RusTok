use std::{fs, path::PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|path| path.parent())
        .and_then(|path| path.parent())
        .expect("workspace root")
        .to_path_buf()
}

fn read(relative: &str) -> String {
    fs::read_to_string(repo_root().join(relative))
        .unwrap_or_else(|error| panic!("failed to read {relative}: {error}"))
}

#[test]
fn graphql_route_resolution_rechecks_exact_category_visibility() {
    let source = read("crates/modules/rustok-forum/src/graphql/category_route_query.rs");
    for marker in [
        "forum_storefront_category_route",
        ".category_route_service(db.clone())",
        "StorageScope::graphql(ctx, None)?",
        ".resolve(storage, &locale, &slug, Some(default_locale))",
        ".category_audience_read_service(db.clone())",
        ".with_publication_locales(publication.policy())",
        "ForumPublicationLocale::admit_route(",
        "ForumCategoryReadOperation::SelectedCategory",
        "ForumCategoryReadTransport::Graphql",
        "get_authenticated_storefront_list_visible_with_audience_context",
        "get_public_storefront_visible_with_locale_fallback",
        "if !forum_channel_enabled(ctx).await?",
    ] {
        assert!(source.contains(marker), "missing GraphQL marker: {marker}");
    }
    assert!(!source.contains("pub alias_id"));
    assert!(!source.contains("pub alias_reason"));
    assert!(!source.contains("tenant_id"));
}

#[test]
fn native_route_resolution_uses_trusted_context_and_same_owners() {
    let source =
        read("crates/modules/rustok-forum/storefront/src/transport/native_server_adapter.rs");
    for marker in [
        "expect_context::<HostRuntimeContext>()",
        "extract::<TenantContext>()",
        "extract::<OptionalAuthContext>()",
        "extract::<RequestContext>()",
        "ForumCategoryRouteService::new(db.clone())",
        "ForumCategoryAudienceReadService::with_audience_facts",
        "ForumCategoryReadTransport::NativeServer",
        "ForumCategoryReadOperation::SelectedCategory",
        "get_authenticated_storefront_list_visible_with_audience_context",
        "get_public_storefront_visible_with_locale_fallback",
        "ForumChannelAvailability::from_host(runtime)",
        ".for_request(tenant_id, request)",
    ] {
        assert!(source.contains(marker), "missing native marker: {marker}");
    }
    let route = source
        .split_once("async fn storefront_category_route_native(")
        .expect("native category route")
        .1
        .split("\n#[")
        .next()
        .unwrap();
    assert!(!route.contains("access_token"));
    assert!(route.contains("StorageScope::admitted(&tenant, auth.as_ref(), None)"));
    assert!(!route.contains("tenant_id"));
}

#[test]
fn storefront_deep_link_uses_existing_category_list_permission_boundary() {
    let inline_owner = read("crates/modules/rustok-forum/src/services/category_audience_read.rs");
    let contract = read(
        "crates/modules/rustok-forum/contracts/forum-category-route-storefront-transport.json",
    );
    assert!(
        inline_owner.contains("enforce_scope(&security, Resource::ForumCategories, Action::List)")
    );
    assert!(
        inline_owner.contains("get_authenticated_storefront_list_visible_with_audience_context")
    );
    assert!(contract.contains("\"authenticated_permission_boundary\": \"forum_categories:list\""));
}

#[test]
fn public_dto_and_adapters_have_graphql_native_parity() {
    let model = read("crates/modules/rustok-forum/storefront/src/model.rs");
    let graphql = read("crates/modules/rustok-forum/storefront/src/transport/graphql_adapter.rs");
    let native =
        read("crates/modules/rustok-forum/storefront/src/transport/native_server_adapter.rs");
    let transport = read("crates/modules/rustok-forum/storefront/src/transport/mod.rs");
    let storefront_lib = read("crates/modules/rustok-forum/storefront/src/lib.rs");

    for marker in [
        "StorefrontForumCategoryRouteDisposition",
        "StorefrontForumCategoryRouteDescriptor",
        "StorefrontForumCategoryRouteResolution",
        "requested_locale",
        "requested_slug",
    ] {
        assert!(model.contains(marker), "missing model marker: {marker}");
    }
    assert!(graphql.contains("forumStorefrontCategoryRoute(locale: $locale, slug: $slug)"));
    assert!(graphql.contains("categoryId locale slug path"));
    assert!(native.contains("map_native_category_route_resolution"));
    assert!(transport.contains("resolve_storefront_category_route"));
    assert!(storefront_lib.contains("resolve_storefront_category_route"));
    assert!(!model.contains("StorefrontForumCategoryRouteGone"));
}

#[test]
fn transport_slice_does_not_mount_or_add_seo_policy() {
    let contract = read(
        "crates/modules/rustok-forum/contracts/forum-category-route-storefront-transport.json",
    );
    let docs = read("crates/modules/rustok-forum/docs/README.md");
    for marker in [
        "\"category_route_mounted_in_host\": false",
        "\"category_links_changed\": false",
        "\"http_status_mapping_changed\": false",
        "\"seo_or_hreflang_changed\": false",
        "\"new_migration\": false",
    ] {
        assert!(
            contract.contains(marker),
            "missing contract marker: {marker}"
        );
    }
    // The FORUM-24N contract records that historical slice, not the later mounts.
    assert!(docs.contains("FORUM-24N exposes visibility-safe category route decisions"));
    assert!(docs.contains("FORUM-24O mounts the canonical localized category route"));
}

#[test]
fn category_route_context_is_bound_before_route_lookup() {
    let graphql = read("crates/modules/rustok-forum/src/graphql/category_route_query.rs");
    let native =
        read("crates/modules/rustok-forum/storefront/src/transport/native_server_adapter.rs");
    let graphql = graphql
        .split("async fn resolve_authorized_public_category_route(")
        .nth(1)
        .expect("GraphQL category route owner");
    let native = native
        .split("async fn storefront_category_route_native(")
        .nth(1)
        .expect("native category route owner");
    for (source, lookup) in [
        (graphql, ".category_route_service(db.clone())"),
        (native, "ForumCategoryRouteService::new("),
    ] {
        let context = source
            .find("validate_forum_read_context(")
            .expect("context admission");
        let route = source.find(lookup).expect("route lookup");
        assert!(context < route);
    }
}
