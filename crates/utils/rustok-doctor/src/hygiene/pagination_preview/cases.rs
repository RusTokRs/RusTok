use std::path::Path;

use super::*;

const SERVER: &str = "apps/server/src/common/pagination.rs";
const FULFILLMENT: &str = "crates/modules/rustok-fulfillment/src/services/fulfillment.rs";
const PAYMENT: &str = "crates/modules/rustok-payment/src/services/payment.rs";
const SHIPPING: &str = "crates/modules/rustok-commerce/src/services/shipping_profile.rs";
const PRODUCT: &str = "crates/modules/rustok-product/src/services/catalog/queries.rs";

macro_rules! repo_source {
    ($path:literal) => {
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../", $path))
    };
}

const SERVER_OWNER: Owner<'_> = Owner {
    implementation: "PaginationParams",
    method: "offset",
    input_type: "PaginationParams",
    input_name: "self",
};
const FULFILLMENT_OWNER: Owner<'_> = Owner {
    implementation: "FulfillmentService",
    method: "list_fulfillments",
    input_type: "ListFulfillmentsInput",
    input_name: "input",
};

fn compare(
    path: &str,
    source: &str,
    dto: &str,
    owner: Owner<'_>,
    expected: Option<(&str, Bounds)>,
) {
    let candidate = observe(source, dto, owner).expect("paired source and owner declaration");
    assert_eq!(
        candidate
            .as_ref()
            .map(|finding| (&source[finding.expression.clone()], finding.size_factor)),
        expected,
        "{path}: {}",
        owner.method,
    );
    let (legacy, parse_failed) =
        crate::hygiene::scan_crate_source_with_status(Path::new(path), source, &Default::default());
    assert!(parse_failed.is_none());
    if let Some(finding) = candidate {
        assert_eq!(finding.page_factor, Bounds(0, u64::MAX - 1));
        let line = source.as_bytes()[..finding.expression.start]
            .iter()
            .filter(|&&byte| byte == b'\n')
            .count()
            + 1;
        assert!(
            !legacy.iter().any(|finding| finding.line == line),
            "{path}:{line} already has a legacy finding",
        );
    }
}

#[test]
fn pagination_replay_detects_historical_misses_but_not_repairs() {
    // Exact arithmetic excerpts from the cited Git blobs, with unrelated
    // methods and queries omitted. Current comparisons below use whole files.
    let server = |calculation| {
        format!(
            r#"
pub struct PaginationParams {{
    pub page: u64,
    pub per_page: u64,
}}
impl PaginationParams {{
    pub fn offset(&self) -> u64 {{
        {calculation}
    }}
}}"#
        )
    };
    let server_before = "(self.page.saturating_sub(1)) * self.per_page"; // e40c50397fd8:22
    let server_after = "self.page.max(1).saturating_sub(1).saturating_mul(self.limit())"; // 87725d2f:33
    for (calculation, expected) in [
        (server_before, Some((server_before, Bounds::U64))),
        (server_after, None),
    ] {
        let source = server(calculation);
        compare(SERVER, &source, &source, SERVER_OWNER, expected);
    }
    let dto = "pub struct ListFulfillmentsInput { pub page: u64, pub per_page: u64 }";
    let fulfillment = |calculation| {
        format!(
            r#"
impl FulfillmentService {{
    pub async fn list_fulfillments(
        &self,
        tenant_id: Uuid,
        input: ListFulfillmentsInput,
    ) -> FulfillmentResult<(Vec<FulfillmentResponse>, u64)> {{
        let page = input.page.max(1);
        let per_page = input.per_page.clamp(1, 100);
        let offset = {calculation};
    }}
}}"#
        )
    };
    let before = "(page.saturating_sub(1)) * per_page"; // 4842c410415f:612
    let after = "fulfillment_list_offset(page, per_page)"; // b0b67a08:612
    compare(
        FULFILLMENT,
        &fulfillment(before),
        dto,
        FULFILLMENT_OWNER,
        Some((before, Bounds(1, 100))),
    );
    compare(
        FULFILLMENT,
        &fulfillment(after),
        dto,
        FULFILLMENT_OWNER,
        None,
    );
}

#[test]
fn pagination_replay_distinguishes_live_offsets_and_known_controls() {
    let server = repo_source!("apps/server/src/common/pagination.rs");
    compare(SERVER, server, server, SERVER_OWNER, None);
    compare(
        FULFILLMENT,
        repo_source!("crates/modules/rustok-fulfillment/src/services/fulfillment.rs"),
        repo_source!("crates/modules/rustok-fulfillment/src/dto/fulfillment.rs"),
        FULFILLMENT_OWNER,
        None,
    );
    let expected = Some(("(page.saturating_sub(1)) * per_page", Bounds(1, 100)));
    for (method, input_type) in [
        ("list_collections", "ListPaymentCollectionsInput"),
        ("list_refunds", "ListRefundsInput"),
    ] {
        compare(
            PAYMENT,
            repo_source!("crates/modules/rustok-payment/src/services/payment.rs"),
            repo_source!("crates/modules/rustok-payment/ports/src/dto.rs"),
            Owner {
                implementation: "PaymentService",
                method,
                input_type,
                input_name: "input",
            },
            expected,
        );
    }
    compare(
        SHIPPING,
        repo_source!("crates/modules/rustok-commerce/src/services/shipping_profile.rs"),
        repo_source!("crates/modules/rustok-commerce/src/dto/shipping_profile.rs"),
        Owner {
            implementation: "ShippingProfileService",
            method: "list_shipping_profiles",
            input_type: "ListShippingProfilesInput",
            input_name: "input",
        },
        expected,
    );
    let product = repo_source!("crates/modules/rustok-product/src/services/catalog/queries.rs");
    let (legacy, parse_failed) = crate::hygiene::scan_crate_source_with_status(
        Path::new(PRODUCT),
        product,
        &Default::default(),
    );
    assert!(parse_failed.is_none());
    assert!(product.contains(".and_then(|page| page.checked_mul(per_page))"));
    assert!(
        !legacy
            .iter()
            .any(|finding| finding.pattern_id.contains("PAGINATION"))
    );
}

#[test]
fn pagination_replay_leaves_bounded_and_unproven_offsets_alone() {
    let dto = "struct ListFulfillmentsInput { page: u64, per_page: u64 }";
    let source = |prefix, page, offset| {
        format!(
            r#"
impl FulfillmentService {{
    fn list_fulfillments(&self, input: ListFulfillmentsInput) {{
        {prefix}
        let page = {page};
        let per_page = input.per_page.clamp(1, 100);
        let offset = {offset};
    }}
}}"#
        )
    };
    let page = "input.page.max(1)";
    let offset = "(page.saturating_sub(1)) * per_page";
    for (prefix, page, offset) in [
        ("", "input.page.clamp(1, 10_000)", offset),
        ("", "input.page.min(1)", offset),
        ("", page, "page.saturating_sub(1).checked_mul(per_page)"),
        ("", page, "page.saturating_sub(1).saturating_mul(per_page)"),
        ("if input.page > 10_000 { return; }", page, offset),
        ("let input = bounded(input);", page, offset),
        ("normalize!();", page, offset),
        ("", "input.page.clamp(100, 1)", offset),
        ("", "input.page.max(1).custom_bound()", offset),
    ] {
        assert_eq!(
            observe(&source(prefix, page, offset), dto, FULFILLMENT_OWNER),
            Ok(None)
        );
    }
    assert_eq!(
        observe(
            &source("", page, offset),
            &dto.replace("u64", "Custom"),
            FULFILLMENT_OWNER
        ),
        Err("unavailable primitive DTO fields"),
    );
    assert_eq!(
        observe("fn broken(", dto, FULFILLMENT_OWNER),
        Err("source parse failed")
    );
}

#[test]
#[ignore = "requires locally available historical Git objects"]
fn pagination_replay_exact_historical_blobs() {
    let read = |rev: &str, path: &str| {
        let out = std::process::Command::new("git")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["show", &format!("{rev}:{path}")])
            .output()
            .expect("run git show");
        assert!(out.status.success(), "git show {rev}:{path} failed");
        String::from_utf8(out.stdout).expect("UTF-8 source")
    };
    for (revision, expected) in [
        (
            "e40c50397fd88a85c562b9b798af7af357eff481",
            Some(("(self.page.saturating_sub(1)) * self.per_page", Bounds::U64)),
        ),
        ("87725d2f9d665bd8ffd5e6b88ec7903430bd7209", None),
    ] {
        let source = read(revision, SERVER);
        compare(SERVER, &source, &source, SERVER_OWNER, expected);
    }
    for (revision, expected) in [
        (
            "4842c410415fea3cdbed70b8ff7644f875858f77",
            Some(("(page.saturating_sub(1)) * per_page", Bounds(1, 100))),
        ),
        ("b0b67a08886537291e2712ec29d8f6a1061a83bc", None),
    ] {
        compare(
            FULFILLMENT,
            &read(revision, FULFILLMENT),
            &read(
                revision,
                "crates/modules/rustok-fulfillment/src/dto/fulfillment.rs",
            ),
            FULFILLMENT_OWNER,
            expected,
        );
    }
}
