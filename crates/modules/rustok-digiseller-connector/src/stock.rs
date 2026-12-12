use rustok_api::context::TenantContext;
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    client::{Failure, VerifiedPurchase},
    config::Product,
};

/// Receipt for the same seller and external invoice.
#[derive(Deserialize)]
pub struct ReceiptStatus {
    pub id: Uuid,
    pub issued: bool,
}

/// A verified purchase to submit to the seller's configured store.
pub struct Order<'a> {
    pub invoice_id: &'a str,
    pub line_id: &'a str,
    pub pool: &'a str,
    pub quantity: u32,
    pub paid_at: Option<i64>,
}

/// Audited disclosure from Digital Keys. Never log or persist the plaintext.
#[derive(Deserialize)]
pub struct DeliveredKey {
    pub line_id: String,
    pub product_key: SecretString,
}

#[derive(Clone, Copy, Debug)]
pub struct StockUnavailable;

/// Operations bound to one authorized Digital Keys seller and store.
/// The implementation must enforce owner admission.
#[async_trait::async_trait]
pub trait StockGateway: Send + Sync {
    async fn availability(
        &self,
        tenant: Option<&TenantContext>,
        pool: &str,
    ) -> Result<i64, StockUnavailable>;
    async fn lookup(
        &self,
        tenant: Option<&TenantContext>,
        invoice_id: &str,
    ) -> Result<Option<ReceiptStatus>, StockUnavailable>;
    async fn submit(
        &self,
        tenant: Option<&TenantContext>,
        order: Order<'_>,
    ) -> Result<Uuid, StockUnavailable>;
    /// Return None only when issuance is pending or stock is insufficient.
    async fn disclose(
        &self,
        tenant: Option<&TenantContext>,
        id: Uuid,
    ) -> Result<Option<Vec<DeliveredKey>>, StockUnavailable>;
}

pub(crate) async fn deliver(
    stock: &dyn StockGateway,
    tenant: Option<&TenantContext>,
    invoice: u64,
    product: &Product,
    purchase: VerifiedPurchase,
) -> Result<Option<String>, Failure> {
    let invoice_id = invoice.to_string();
    let line_id = product.product_id.to_string();
    // Use the saved receipt on retries, even if the configured pool changed.
    let id = match stock
        .lookup(tenant, &invoice_id)
        .await
        .map_err(|_| Failure::Rustok)?
    {
        Some(receipt) if !purchase.already_delivered || receipt.issued => receipt.id,
        None if !purchase.already_delivered => stock
            .submit(
                tenant,
                Order {
                    invoice_id: &invoice_id,
                    line_id: &line_id,
                    pool: &product.pool,
                    quantity: purchase.quantity,
                    paid_at: purchase.paid_at,
                },
            )
            .await
            .map_err(|_| Failure::Rustok)?,
        _ => return Err(Failure::InvalidPurchase),
    };
    let Some(keys) = stock
        .disclose(tenant, id)
        .await
        .map_err(|_| Failure::Rustok)?
    else {
        return Ok(None);
    };
    if keys.len() != purchase.quantity as usize
        || keys
            .iter()
            .any(|key| key.line_id != line_id || key.product_key.expose_secret().is_empty())
    {
        return Err(Failure::Rustok);
    }
    let mut goods = String::new();
    for key in keys {
        if !goods.is_empty() {
            goods.push_str("<br>\n");
        }
        goods.push_str(&html_escape::encode_text(key.product_key.expose_secret()));
    }
    // Supplier API requires identical goods on retry and gives no handoff acknowledgement.
    Ok(Some(goods))
}
