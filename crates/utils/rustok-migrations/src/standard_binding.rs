//! Historical Standard composition marker and its feature-derived identity.
//! Kept together so a compiled migration source report can fingerprint the
//! marker without pulling in unrelated or disabled composition sources.
use sea_orm_migration::prelude::{DbErr, MigrationTrait};
use sea_orm_migration::sea_orm::{EntityTrait, PaginatorTrait};
use sea_orm_migration::seaql_migrations::Entity as Journal;

pub(super) const STANDARD_BINDING_PREFIX: &str = "m20250101_000000_bind_standard_scope_";

/// One normalized binding per executable Standard inventory, not one
/// migration per omitted owner. Keep the historical full plan unmarked.
pub(super) fn standard_binding() -> Option<&'static str> {
    static BINDING: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    BINDING
        .get_or_init(|| {
            use sha2::{Digest, Sha256};

            let mut absent = Vec::new();
            if !cfg!(feature = "accounting-schema") {
                absent.push("accounting");
            }
            if !cfg!(feature = "ai-schema") {
                absent.push("ai");
            }
            if !cfg!(feature = "alloy-schema") {
                absent.push("alloy");
            }
            if !cfg!(feature = "blog-schema") {
                absent.push("blog");
            }
            if !cfg!(feature = "catalog-schema") {
                absent.extend(["pricing", "product", "product_bundles"]);
            }
            if !cfg!(feature = "checkout-schema") {
                absent.extend([
                    "cart",
                    "commerce",
                    "fulfillment",
                    "inventory",
                    "order",
                    "payment",
                ]);
            }
            if !cfg!(feature = "comments-schema") {
                absent.push("comments");
            }
            if !cfg!(feature = "content-schema") {
                absent.push("content");
            }
            if !cfg!(feature = "customer-schema") {
                absent.push("customer");
            }
            if !cfg!(feature = "digital-key-schema") {
                absent.push("digital_key");
            }
            if !cfg!(feature = "forms-schema") {
                absent.push("forms");
            }
            if !cfg!(feature = "forum-schema") {
                absent.push("forum");
            }
            if !cfg!(feature = "marketplace-allocation-schema") {
                absent.push("marketplace_allocation");
            }
            if !cfg!(feature = "marketplace-commission-schema") {
                absent.push("marketplace_commission");
            }
            if !cfg!(feature = "marketplace-balance-schema") {
                absent.push("marketplace_balance");
            }
            if !cfg!(feature = "marketplace-listing-schema") {
                absent.push("marketplace_listing");
            }
            if !cfg!(feature = "marketplace-seller-schema") {
                absent.push("marketplace_seller");
            }
            if !cfg!(feature = "marketplace-payout-schema") {
                absent.push("marketplace_payout");
            }
            if !cfg!(feature = "mcp-schema") {
                absent.push("mcp");
            }
            if !cfg!(feature = "media-schema") {
                absent.push("media");
            }
            if !cfg!(feature = "moderation-schema") {
                absent.push("moderation");
            }
            if !cfg!(feature = "navigation-schema") {
                absent.push("navigation");
            }
            if !cfg!(feature = "pages-schema") {
                absent.push("pages");
            }
            if !cfg!(feature = "product-relations-schema") {
                absent.push("product_relations");
            }
            if !cfg!(feature = "profiles-schema") {
                absent.push("profiles");
            }
            if !cfg!(feature = "region-schema") {
                absent.push("region");
            }
            if !cfg!(feature = "seo-schema") {
                absent.push("seo");
            }
            if !cfg!(feature = "social-graph-schema") {
                absent.push("social_graph");
            }
            if !cfg!(feature = "taxonomy-schema") {
                absent.push("taxonomy");
            }
            if !cfg!(feature = "workflow-schema") {
                absent.push("workflow");
            }
            if absent.is_empty() {
                return None;
            }
            absent.sort_unstable();
            // Bounded journal identifier even when many more owners opt out.
            // Only stable owner slugs participate, not local paths or Cargo order.
            let digest = hex::encode(Sha256::digest(absent.join(",").as_bytes()));
            Some(format!("{STANDARD_BINDING_PREFIX}{digest}"))
        })
        .as_deref()
}

pub(super) struct BindStandardComposition(pub(super) &'static str);
impl sea_orm_migration::MigrationName for BindStandardComposition {
    fn name(&self) -> &str {
        self.0
    }
}

#[async_trait::async_trait]
impl MigrationTrait for BindStandardComposition {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &sea_orm_migration::SchemaManager) -> Result<(), DbErr> {
        if Journal::find().count(manager.get_connection()).await? != 0
            || manager.has_table("tenants").await?
            || manager.has_table("sys_events").await?
        {
            return Err(DbErr::Migration(
                "a scoped Standard plan can only be bound to a fresh installation".into(),
            ));
        }
        Ok(())
    }
}
