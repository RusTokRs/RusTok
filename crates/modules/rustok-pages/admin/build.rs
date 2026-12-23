#[path = "../../../utils/rustok-build/src/module_manifest_contribution.rs"]
pub mod module_manifest_contribution;

use module_manifest_contribution::normalize_module_contribution_manifest;
use std::env;
use std::fs;
use std::path::PathBuf;

const MODULE_MANIFEST_RELATIVE_PATH: &str = "../rustok-module.toml";
const GENERATED_FILE: &str = "pages_contribution_manifest.rs";

fn main() {
    println!("cargo:rerun-if-changed={MODULE_MANIFEST_RELATIVE_PATH}");
    println!(
        "cargo:rerun-if-changed=../../../utils/rustok-build/src/module_manifest_contribution.rs"
    );

    // INVARIANT: CARGO_MANIFEST_DIR is set by Cargo during build.
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let manifest_path = manifest_dir.join(MODULE_MANIFEST_RELATIVE_PATH);
    let source = fs::read_to_string(&manifest_path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", manifest_path.display()));
    let normalized = normalize_module_contribution_manifest(&source)
        .unwrap_or_else(|error| {
            panic!(
                "invalid {} contribution metadata: {error}",
                manifest_path.display()
            )
        })
        .unwrap_or_else(|| {
            panic!(
                "{} must declare fba.builder_consumer.contribution_manifest",
                manifest_path.display()
            )
        });

    if normalized.module_id != "pages" {
        panic!(
            "Pages admin contribution generator requires module.slug='pages', got '{}'",
            normalized.module_id
        );
    }
    // INVARIANT: CARGO_PKG_VERSION is set by Cargo during build.
    let cargo_version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    if normalized.owner_version != cargo_version {
        panic!(
            "Pages module.version '{}' must match rustok-pages-admin package version '{cargo_version}'",
            normalized.owner_version
        );
    }

    let landing = normalized
        .role("landing_blocks")
        .unwrap_or_else(|| panic!("contribution_manifest must declare role='landing_blocks'"));
    let metadata = normalized
        .role("metadata")
        .unwrap_or_else(|| panic!("contribution_manifest must declare role='metadata'"));
    let shop_catalog = normalized
        .role("shop_catalog_block")
        .unwrap_or_else(|| panic!("contribution_manifest must declare role='shop_catalog_block'"));
    assert!(
        shop_catalog.surface == "admin"
            && shop_catalog.provider == normalized.owner_provider
            && shop_catalog.blocks.iter().map(String::as_str).eq([
                "rustok.pages.shop_catalog",
                "rustok.pages.shop_categories",
                "rustok.pages.shop_new_products",
            ]),
        "Pages Shop catalog blocks must declare overall, categories and new products in order"
    );
    let blog_editorial = normalized.role("blog_editorial_blocks").unwrap_or_else(|| {
        panic!("contribution_manifest must declare role='blog_editorial_blocks'")
    });
    assert!(
        blog_editorial.surface == "admin"
            && blog_editorial.provider == normalized.owner_provider
            && blog_editorial.blocks.iter().map(String::as_str).eq([
                "rustok.pages.blog_featured",
                "rustok.pages.blog_categories",
                "rustok.pages.blog_latest",
                "rustok.pages.blog_search",
                "rustok.pages.blog_rss",
                "rustok.pages.blog_tags",
                "rustok.pages.blog_archive",
            ]),
        "Pages Editorial Blog blocks must declare featured, categories, latest, search, RSS, tags and archive in order"
    );
    let forum_workspace = normalized.role("forum_workspace_block").unwrap_or_else(|| {
        panic!("contribution_manifest must declare role='forum_workspace_block'")
    });
    assert!(
        forum_workspace.surface == "admin"
            && forum_workspace.provider == normalized.owner_provider
            && forum_workspace.blocks.iter().map(String::as_str).eq([
                "rustok.pages.forum_workspace",
                "rustok.pages.forum_categories",
                "rustok.pages.forum_topics",
                "rustok.pages.forum_opening",
                "rustok.pages.forum_replies",
                "rustok.pages.forum_outline",
                "rustok.pages.forum_tags",
                "rustok.pages.forum_composer",
                "rustok.pages.forum_breadcrumbs",
                "rustok.pages.forum_actions",
                "rustok.pages.forum_new_topic",
                "rustok.pages.forum_listing_header",
                "rustok.pages.forum_feed_filters",
                "rustok.pages.forum_related_topics",
            ]),
        "Pages Forum workspace must declare workspace, feed and thread blocks in order"
    );
    if landing.surface != "admin" || metadata.surface != "admin" {
        panic!(
            "Pages landing_blocks and metadata contribution roles must remain on the admin surface"
        );
    }
    if landing.provider == normalized.owner_provider {
        panic!("landing_blocks contribution must target a declared external provider");
    }
    if metadata.provider != normalized.owner_provider {
        panic!(
            "metadata contribution must target owner provider '{}'",
            normalized.owner_provider
        );
    }
    let fly_builtin_version = normalized
        .target_providers
        .get(&landing.provider)
        .unwrap_or_else(|| {
            panic!(
                "landing_blocks provider '{}' is not version-pinned",
                landing.provider
            )
        });
    let metadata_property_editor_id = metadata.property_editor_id.as_deref().unwrap_or_else(|| {
        panic!("metadata contribution must declare exactly one property editor")
    });
    let metadata_component_type = metadata
        .property_editor_component_type
        .as_deref()
        .unwrap_or_else(|| panic!("metadata property editor must declare component_type"));
    // INVARIANT: Normalized manifest was validated from valid TOML structure and is guaranteed serializable.
    let manifest_json = normalized
        .manifest_json()
        .expect("generated Pages contribution manifest must serialize");

    let mut generated = String::from(
        "// @generated by rustok-pages-admin/build.rs through rustok-build module metadata tooling from ../rustok-module.toml.\n// Do not edit by hand.\n\n",
    );
    push_str_const(&mut generated, "PAGES_MODULE_ID", &normalized.module_id);
    push_str_const(
        &mut generated,
        "PAGES_OWNER_PROVIDER",
        &normalized.owner_provider,
    );
    push_str_const(
        &mut generated,
        "PAGES_OWNER_PROVIDER_VERSION",
        &normalized.owner_version,
    );
    push_str_const(&mut generated, "FLY_BUILTIN_PROVIDER", &landing.provider);
    push_str_const(
        &mut generated,
        "FLY_BUILTIN_PROVIDER_VERSION",
        fly_builtin_version,
    );
    push_str_const(
        &mut generated,
        "PAGES_LANDING_BLOCKS_CONTRIBUTION_ID",
        &landing.id,
    );
    push_str_const(
        &mut generated,
        "PAGES_METADATA_CONTRIBUTION_ID",
        &metadata.id,
    );
    push_str_const(
        &mut generated,
        "PAGES_METADATA_PROPERTY_EDITOR_ID",
        metadata_property_editor_id,
    );
    push_str_const(
        &mut generated,
        "PAGES_METADATA_COMPONENT_TYPE",
        metadata_component_type,
    );
    push_str_slice_const(
        &mut generated,
        "PAGES_BUILDER_CAPABILITIES",
        &normalized.builder_capabilities,
    );
    push_str_slice_const(
        &mut generated,
        "PAGES_LANDING_BLOCK_CAPABILITIES",
        &landing.required_capabilities,
    );
    push_str_slice_const(
        &mut generated,
        "PAGES_METADATA_CAPABILITIES",
        &metadata.required_capabilities,
    );
    push_str_const(
        &mut generated,
        "PAGES_SHOP_CATALOG_CONTRIBUTION_ID",
        &shop_catalog.id,
    );
    push_str_slice_const(
        &mut generated,
        "PAGES_SHOP_CATALOG_BLOCK_IDS",
        &shop_catalog.blocks,
    );
    push_str_const(
        &mut generated,
        "PAGES_BLOG_EDITORIAL_CONTRIBUTION_ID",
        &blog_editorial.id,
    );
    push_str_slice_const(
        &mut generated,
        "PAGES_BLOG_EDITORIAL_BLOCK_IDS",
        &blog_editorial.blocks,
    );
    push_str_const(
        &mut generated,
        "PAGES_FORUM_WORKSPACE_CONTRIBUTION_ID",
        &forum_workspace.id,
    );
    push_str_slice_const(
        &mut generated,
        "PAGES_FORUM_WORKSPACE_BLOCK_IDS",
        &forum_workspace.blocks,
    );
    push_str_slice_const(&mut generated, "PAGES_LANDING_BLOCK_IDS", &landing.blocks);
    generated.push_str(&format!(
        "pub const GENERATED_PAGES_CONTRIBUTION_MANIFEST_JSON: &str = {manifest_json:?};\n"
    ));

    // INVARIANT: OUT_DIR is set by Cargo during build.
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    // INVARIANT: Target OUT_DIR is guaranteed writable during build.
    fs::write(out_dir.join(GENERATED_FILE), generated)
        .expect("write generated Pages contribution manifest");
}

fn push_str_const(output: &mut String, name: &str, value: &str) {
    output.push_str(&format!("pub const {name}: &str = {value:?};\n"));
}

fn push_str_slice_const(output: &mut String, name: &str, values: &[String]) {
    output.push_str(&format!("pub const {name}: &[&str] = &["));
    for value in values {
        output.push_str(&format!("{value:?},"));
    }
    output.push_str("];\n");
}
