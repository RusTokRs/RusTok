#[test]
fn crate_api_defines_minimal_contract_sections() {
    let api = include_str!("../../CRATE_API.md");
    for marker in [
        "## Platform Capability Bindings",
        "## Domain Collaborations",
        "## Minimum Contract Set",
        "### Input DTOs/Commands",
        "### Domain Invariants",
        "### Events / Outbox Side Effects",
        "### Errors / Failure Codes",
    ] {
        assert!(
            api.contains(marker),
            "CRATE_API.md must contain section: {marker}"
        );
    }
}

#[test]
fn mounted_editor_uses_shared_media_panel_and_preserves_document_draft() {
    let editor = include_str!("../ui/product_editor.rs");
    let panel = include_str!("../ui/leptos.rs");
    assert!(editor.contains("<ProductMediaPanel"));
    assert!(!editor.contains("let on_add_image ="));
    assert!(!editor.contains("let on_delete_image ="));
    assert!(editor.contains("current.images = detail.images;"));
    assert!(editor.contains("media_refresh_required.set(false)"));
    assert!(panel.contains("pub(super) fn ProductMediaPanel("));
    assert!(panel.contains("!before_begin.run(())"));
    assert!(panel.contains("MediaWriteOutcome::Confirmed(settled)"));
    assert!(panel.contains("submit_media.run(None)"));
}

#[test]
fn media_picker_prefills_the_existing_journaled_attach_form() {
    let manifest = include_str!("../../Cargo.toml");
    let panel = include_str!("../ui/leptos.rs");
    for marker in [
        "rustok-media-admin = { path = \"../../rustok-media/admin\", default-features = false }",
        "rustok-media-admin/hydrate",
        "rustok-media-admin/ssr",
    ] {
        assert!(
            manifest.contains(marker),
            "missing Media UI composition: {marker}"
        );
    }
    let (_, media_panel) = panel
        .split_once("pub(super) fn ProductMediaPanel(")
        .unwrap();
    let (media_panel, _) = media_panel
        .split_once("/// Mounted editor section")
        .unwrap();
    let (_, picker) = media_panel
        .split_once("<rustok_media_admin::MediaImagePicker")
        .unwrap();
    let (picker, _) = picker.split_once("/>").unwrap();
    assert!(picker.contains("disabled=picker_disabled"));
    assert!(picker.contains("picker_disabled.get_untracked()"));
    assert!(picker.contains("parse_product_media_asset_id(&id)"));
    assert!(picker.contains("set_media_id.set(id)"));
    assert!(!picker.contains("submit_media.run"));
    assert!(media_panel.contains("submit_media.run(Some(MediaRequest::Add"));
    assert!(media_panel.contains("media_write::prepare(&saved, request, scope.locale)"));
    assert!(media_panel.contains("!saved.scope.same_identity(&scope) || saved.state.is_pending()"));
    assert!(media_panel.contains("prop:value=move || media_id.get()"));
}

#[test]
fn media_recovery_is_mounted_before_the_document_lock_and_fences_settlement() {
    let editor = include_str!("../ui/product_editor.rs");
    let panel = include_str!("../ui/leptos.rs");
    let transport = include_str!("../transport/media_write.rs");
    let mount = editor.find("<ProductMediaPanel").unwrap();
    let lock = editor
        .find("// Recovery is deliberately outside the locked document fieldset.")
        .unwrap();
    assert!(mount < lock);
    assert!(editor.contains(
        "media_bootstrap.set(Some((stamp.generation, tok.clone(), ten.clone(), bootstrap.clone())))"
    ));
    assert!(editor.contains("media_locked.get_untracked() || media_unavailable"));
    let (_, panel) = panel
        .split_once("pub(super) fn ProductMediaPanel(")
        .unwrap();
    let (panel, _) = panel.split_once("/// Mounted editor section").unwrap();
    assert!(panel.contains("product: Signal<Option<ProductDetail>>"));
    assert!(panel.contains("None if saved.state.is_pending() => saved"));
    let fence = panel
        .find("auth_scope.try_get_untracked() != Some(stamp)")
        .unwrap();
    let settlement = panel
        .find("write_journal::store(&pending, &settled)")
        .unwrap();
    assert!(fence < settlement);
    let (_, send) = transport.split_once("pub(crate) async fn send(").unwrap();
    assert!(!send.contains("write_journal::store("));
}

#[test]
fn product_write_siblings_share_busy_fence_and_verify_media_before_new_variant_requests() {
    let axes = include_str!("../ui/variant_axes.rs");
    let (preview, apply) = axes.split_once("let apply = move |_|").unwrap();
    assert!(!preview.contains("set_busy.set(true)"));
    assert!(apply.contains("set_busy.set(true)"));
    let create = include_str!("../ui/variant_create.rs");
    assert!(create.contains("set_busy.set(true)"));
    let mutation = include_str!("../ui/variant_mutation.rs");
    assert_eq!(mutation.matches("|| !before_begin.run(())").count(), 2);
    for source in [axes, create, mutation] {
        assert!(source.contains("auth_scope.try_get_untracked() != Some(stamp)"));
    }
}

#[test]
fn mounted_document_save_and_retry_share_immutable_owner_gateway() {
    let editor = include_str!("../ui/product_editor.rs");
    let transport = include_str!("../transport/document_write.rs");
    assert!(editor.contains("document_write::prepare(&saved, draft)"));
    assert!(editor.contains("send_document(pending, false)"));
    assert!(editor.contains("send(pending, true)"));
    assert!(!editor.contains("catalog_transport::create_product("));
    assert!(!editor.contains("catalog_transport::update_product("));
    let dispatch = editor.split_once("let send_document =").unwrap().1;
    let fence = dispatch
        .find("auth_scope.try_get_untracked() != Some(stamp)")
        .unwrap();
    let settled = dispatch
        .find("write_journal::store(&pending, &settled)")
        .unwrap();
    assert!(fence < settled);
    assert!(
        editor.find("on:click=retry_document").unwrap()
            < editor
                .find("// Recovery is deliberately outside the locked document fieldset.")
                .unwrap()
    );
    assert!(editor.contains("document_locked.get_untracked()"));
    assert!(editor.contains("on:click=fresh_document"));
    let send = transport.split_once("pub(crate) async fn send(").unwrap().1;
    assert!(send.contains("let key = pending.intent.to_string()"));
    assert!(send.contains("product_lifecycle_graphql::create_product("));
    assert!(send.contains("product_lifecycle_graphql::update_product("));
    assert!(!send.contains("write_journal::store("));
}

#[test]
fn catalog_quick_and_bulk_actions_share_the_durable_serial_dispatch() {
    let grid = include_str!("../ui/product_grid.rs");
    let transport = include_str!("../transport/catalog_write.rs");
    let editor = include_str!("../ui/product_editor.rs");
    assert!(grid.contains("catalog_write::prepare(&saved, operation, ids, scope.locale)"));
    assert!(grid.contains("start_batch.run((CatalogOperation::Delete, vec![id]))"));
    assert!(grid.contains(
        "start_batch.run((CatalogOperation::Delete, selection.get_untracked().to_vec()))"
    ));
    assert!(grid.contains("start_batch.run((operation, vec![id]))"));
    assert!(grid.contains("start_batch.run((operation, selection.get_untracked().to_vec()))"));
    assert!(grid.contains("on:click=retry_batch"));
    assert!(!grid.contains("catalog_transport::delete_product("));
    assert!(!grid.contains("catalog_transport::change_product_status("));
    let loop_body = grid
        .split_once("while pending.state.is_pending()")
        .unwrap()
        .1;
    let fence = loop_body.find("if !current()").unwrap();
    let send = loop_body.find("catalog_write::send_next(").unwrap();
    let store = loop_body
        .find("write_journal::store(&pending, &settled)")
        .unwrap();
    let advance = loop_body.find("pending = settled").unwrap();
    assert!(fence < send && send < store && store < advance);
    assert!(transport.contains("Ok(false) => Ok(CatalogItemOutcome::Unknown"));
    assert!(grid.contains("catalog_write::editor_pending(&scope, id)"));
    assert!(editor.contains("catalog_write::blocks_product(&scope)"));
}
