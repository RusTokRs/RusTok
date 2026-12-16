#[test]
fn product_owner_sql_is_not_embedded_in_search_core_projector() {
    let source = include_str!("../src/projector_core.rs");
    for retired_read in [
        "upsert_product_documents_in",
        "rebuild_product_scope",
        "FROM products p",
        "JOIN product_translations",
        "FROM product_variants",
        "FROM inventory_items",
        "FROM prices pr",
    ] {
        assert!(
            !source.contains(retired_read),
            "Search projector_core must not read or write Product-owned data: {retired_read}"
        );
    }
}
