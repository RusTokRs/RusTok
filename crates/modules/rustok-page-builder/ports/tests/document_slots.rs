use fly::{ComponentChildren, ComponentNode, RenderPolicy};
use rustok_page_builder_ports::{
    blog_editorial_slot::{BLOG_EDITORIAL_ATTRIBUTE, BlogEditorialSlot, read_blog_archive_label},
    document::{
        PAGE_BUILDER_DOCUMENT_FORMAT, PageBuilderDocumentError, validate_page_builder_document,
    },
    forum_workspace_slot::{FORUM_WORKSPACE_ATTRIBUTE, ForumSlotPlacement, ForumWorkspaceSlot},
    landing_artifact::static_publish_render_policy,
    shop_catalog_slot::{
        SHOP_CATALOG_SLOT_ATTRIBUTE, ShopCatalogSlot, parse_shop_catalog_category,
    },
};
use serde_json::json;

#[test]
fn independent_client_uses_the_same_grapesjs_envelope_and_static_resource_policy() {
    assert_eq!(PAGE_BUILDER_DOCUMENT_FORMAT, "grapesjs");
    assert!(
        validate_page_builder_document(
            &json!({"pages":[], "styles":[], "assets":[], "extension": {}})
        )
        .is_ok()
    );
    assert_eq!(
        validate_page_builder_document(&json!({"pages":{}})),
        Err(PageBuilderDocumentError::FieldMustBeArray("pages"))
    );
    assert_eq!(
        validate_page_builder_document(&json!(null)),
        Err(PageBuilderDocumentError::NotAnObject)
    );
    assert_eq!(
        static_publish_render_policy(),
        RenderPolicy {
            allow_http: false,
            ..RenderPolicy::default()
        }
    );
}

#[test]
fn blog_markers_keep_their_exact_wire_shape_and_archive_label_bound() {
    assert_eq!(
        BlogEditorialSlot::ALL.map(BlogEditorialSlot::marker),
        [
            "featured-v1",
            "categories-v1",
            "latest-v1",
            "search-v1",
            "rss-v1",
            "tags-v1",
            "archive-v1",
        ]
    );
    assert!(BlogEditorialSlot::from_marker("latest-v2").is_none());
    for slot in BlogEditorialSlot::ALL {
        assert_eq!(BlogEditorialSlot::from_marker(slot.marker()), Some(slot));
        let ComponentNode::Object(section) = slot.section(Some("example"), slot.default_title())
        else {
            panic!("section")
        };
        let ComponentChildren::Nodes(nodes) = &section.components else {
            panic!("section children")
        };
        let ComponentNode::Object(marker) = &nodes[1] else {
            panic!("marker")
        };
        assert_eq!(
            marker.attributes.get(BLOG_EDITORIAL_ATTRIBUTE),
            Some(&json!(slot.marker()))
        );
        assert_eq!(marker.id.as_deref(), Some("example-data"));
    }
    let utf16_max = "😀".repeat(40);
    let utf16_over = "😀".repeat(41);
    assert_eq!(
        read_blog_archive_label(Some(&utf16_max)),
        Some(utf16_max.as_str())
    );
    assert_eq!(read_blog_archive_label(Some(&utf16_over)), None);
    assert_eq!(read_blog_archive_label(Some("two\nlines")), None);
}

#[test]
fn shop_and_forum_authoring_use_closed_inert_markers() {
    assert_eq!(
        ShopCatalogSlot::ARRIVALS.map(ShopCatalogSlot::product_count),
        [Some(4), Some(8), Some(12)]
    );
    assert!(ShopCatalogSlot::from_marker("new-products-999-v1").is_none());
    assert!(parse_shop_catalog_category(Some("00000000-0000-0000-0000-000000000000")).is_err());
    let ComponentNode::Object(shop) = ShopCatalogSlot::NewProducts.component(Some("shop".into()))
    else {
        panic!("shop")
    };
    assert_eq!(
        shop.attributes.get(SHOP_CATALOG_SLOT_ATTRIBUTE),
        Some(&json!("new-products-v1"))
    );

    assert_eq!(
        ForumWorkspaceSlot::Topics.placement(),
        ForumSlotPlacement::Listing
    );
    assert_eq!(
        ForumWorkspaceSlot::Replies.placement(),
        ForumSlotPlacement::Topic
    );
    assert_eq!(
        ForumWorkspaceSlot::Workspace.placement(),
        ForumSlotPlacement::AnyForumPage
    );
    assert!(ForumWorkspaceSlot::from_marker("replies-v2").is_none());
    for slot in ForumWorkspaceSlot::ALL {
        let ComponentNode::Object(marker) = slot.component() else {
            panic!("forum marker")
        };
        assert_eq!(
            marker.attributes.get(FORUM_WORKSPACE_ATTRIBUTE),
            Some(&json!(slot.marker()))
        );
        assert_eq!(ForumWorkspaceSlot::from_marker(slot.marker()), Some(slot));
    }
}
