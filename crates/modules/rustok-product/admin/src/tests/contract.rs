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
