use std::path::Path;

use super::*;

const MEDIA: &str = "crates/modules/rustok-media/src/service.rs";
const METHODS: [&str; 2] = ["list_with_filters", "list_by_module"];

fn compare(source: &str, method: &str, missing: Option<bool>) {
    let result = observe(source, method).expect("candidate scan");
    let (legacy, parse_failed) = crate::hygiene::scan_crate_source_with_status(
        Path::new(MEDIA),
        source,
        &Default::default(),
    );
    assert!(parse_failed.is_none());
    match (result, missing) {
        (
            Observation::Missing {
                count,
                page,
                drop,
                ready_only_condition,
            },
            Some(conditional),
        ) => {
            assert_eq!(ready_only_condition, conditional);
            assert_eq!(&source[drop.clone()], "filter_map");
            assert!(source[count.clone()].contains(".count("));
            assert!(source[page.clone()].contains(".limit("));
            assert!(count.end < page.start && page.end < drop.start);
            let line = source.as_bytes()[..drop.start]
                .iter()
                .filter(|&&b| b == b'\n')
                .count()
                + 1;
            assert!(
                !legacy.iter().any(|finding| finding.line == line),
                "legacy already reports {method}:{line}"
            );
        }
        (Observation::Prequalified, None) => {}
        (actual, expected) => panic!("{method}: {actual:?} versus {expected:?}"),
    }
}

fn excerpt(method: &str, guard: &str, pre_count: &str, post_count: &str, helper: &str) -> String {
    format!(
        r#"
impl MediaService {{
    async fn {method}(&self) -> Result<(Vec<MediaItem>, u64)> {{
        let mut query = AssetEntity::find()
            .filter(AssetCol::TenantId.eq(tenant_id))
            .filter(AssetCol::LifecycleState.eq(AssetState::Active.as_str()))
            {guard}
            .order_by_desc(AssetCol::CreatedAt)
            .order_by_desc(AssetCol::Id);
        {pre_count}
        {COUNT}
        {post_count}
        {FETCH}
        {RETURN}
    }}
}}
{helper}
"#
    )
}

fn active_helper() -> String {
    format!(
        "fn active_blob_filter(tenant_id: Uuid, ready_images_only: bool) -> sea_orm::sea_query::SimpleExpr {ACTIVE_HELPER}"
    )
}

#[test]
fn media_page_replay_distinguishes_historical_eligibility_from_unchanged_mapping() {
    let fixed_helper = active_helper();
    let ready_helper = format!(
        "fn ready_image_filter(tenant_id: Uuid) -> sea_orm::sea_query::SimpleExpr {READY_HELPER}"
    );
    // Source excerpts of the reviewed query/count/page/mapping contract, not
    // an attempt to compile or run the old Media application.
    compare(
        &excerpt(
            "list_with_filters",
            "",
            &format!("{READY_ONLY}\n{SEARCH}"),
            "",
            &ready_helper,
        ),
        "list_with_filters",
        Some(true),
    );
    compare(
        &excerpt("list_by_module", "", "", "", ""),
        "list_by_module",
        Some(false),
    );
    for (method, arg, optional_search) in [
        ("list_with_filters", "public_images_only", SEARCH),
        ("list_by_module", "false", ""),
    ] {
        compare(
            &excerpt(
                method,
                &format!(".filter(active_blob_filter(tenant_id, {arg}))"),
                optional_search,
                EMPTY,
                &fixed_helper,
            ),
            method,
            None,
        );
    }
}

#[test]
fn media_page_replay_tracks_current_owners_not_other_post_page_filters() {
    let media = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../crates/modules/rustok-media/src/service.rs"
    ));
    for method in METHODS {
        compare(media, method, None);
    }
    for (source, method) in [
        (
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../crates/modules/rustok-brand/src/services/brand/queries.rs"
            )),
            "storefront_directory",
        ),
        (
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../crates/modules/rustok-translation/src/memory.rs"
            )),
            "list_by_module",
        ),
    ] {
        assert_eq!(observe(source, method), Ok(Observation::Unassessed));
    }
}

#[test]
fn media_page_replay_rejects_changed_provenance_and_unverified_guards() {
    let method = "list_by_module";
    for source in [
        excerpt(method, "", "", "let query = other_query;", ""),
        excerpt(method, "", "query = alternate(query);", "", ""),
        excerpt(
            method,
            ".filter(active_blob_filter(tenant_id, false))",
            "",
            "",
            "fn active_blob_filter() { true }",
        ),
        excerpt(
            method,
            ".filter(active_blob_filter(tenant_id, false))",
            "",
            "",
            &active_helper().replace("BlobCol::TenantId.eq(tenant_id)", "Expr::cust(\"TRUE\")"),
        ),
        excerpt(method, "", "", "", "").replace("query.clone().count", "other_query.clone().count"),
        excerpt(method, "", "", "", "").replace(
            ".find_also_related(BlobEntity)",
            ".find_also_related(OtherEntity)",
        ),
        excerpt(method, "", "", "", "").replace(
            "filter_map(|(asset, blob)| blob.map(|blob| self.to_item(asset, blob)))",
            "map(|(asset, blob)| self.to_item(asset, blob))",
        ),
        excerpt(method, "", "", "", "")
            .replace("async fn", "#[cfg(feature = \"optional\")] async fn"),
    ] {
        assert_eq!(
            observe(&source, method),
            Ok(Observation::Unassessed),
            "{source}"
        );
    }
    assert_eq!(observe("fn invalid(", method), Err("source parse failed"));
}

#[test]
#[ignore = "requires locally available historical Git objects"]
fn media_page_replay_exact_historical_blobs() {
    for (rev, before) in [
        ("6d34632c3f73e51e48a70a8f340cf54e7b2ca5c5", true),
        ("90debeb1482ab5650c47ae73a6826d9e9189a217", false),
    ] {
        let out = std::process::Command::new("git")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["show", &format!("{rev}:{MEDIA}")])
            .output()
            .expect("run git show");
        assert!(out.status.success(), "git show {rev}:{MEDIA} failed");
        let source = String::from_utf8(out.stdout).expect("UTF-8 source");
        for method in METHODS {
            compare(
                &source,
                method,
                before.then_some(method == "list_with_filters"),
            );
        }
    }
}
