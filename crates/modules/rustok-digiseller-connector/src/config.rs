use std::{
    collections::{BTreeMap, BTreeSet},
    env,
};

use anyhow::{Context, Result, ensure};
use chrono::FixedOffset;
use secrecy::SecretString;
use serde::Deserialize;

pub struct SupplierConfig {
    pub(crate) seller_id: u64,
    pub(crate) seller_api_key: SecretString,
    pub(crate) supplier_key: SecretString,
    pub(crate) payment_time_offset: Option<FixedOffset>,
    pub(crate) products: BTreeMap<String, Product>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Product {
    pub product_id: u64,
    pub pool: String,
    #[serde(default)]
    pub quantity: Quantity,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Quantity {
    #[default]
    Single,
    Invoice,
}

impl SupplierConfig {
    pub fn from_env() -> Result<Self> {
        let seller_id = required("DIGISELLER_SELLER_ID")?
            .parse::<u64>()
            .context("Invalid DIGISELLER_SELLER_ID")?;
        ensure!(seller_id > 0, "Invalid seller identity");

        let products: BTreeMap<String, Product> =
            serde_json::from_str(&required("DIGISELLER_PRODUCTS")?)
                .map_err(|_| anyhow::anyhow!("Invalid DIGISELLER_PRODUCTS JSON"))?;
        let mut provider_products = BTreeSet::new();
        ensure!(
            !products.is_empty()
                && products.len() <= 1024
                && products.iter().all(|(id, product)| {
                    supplier_id(id)
                        && product.product_id > 0
                        && label(&product.pool)
                        && provider_products.insert(product.product_id)
                }),
            "DIGISELLER_PRODUCTS must map unique product IDs to valid pools"
        );
        let payment_time_offset = match env::var("DIGISELLER_PAYMENT_TIME_OFFSET") {
            Ok(value) => Some(
                value
                    .parse()
                    .context("Invalid DIGISELLER_PAYMENT_TIME_OFFSET")?,
            ),
            Err(env::VarError::NotPresent) => None,
            Err(error) => return Err(error).context("Invalid DIGISELLER_PAYMENT_TIME_OFFSET"),
        };

        Ok(Self {
            seller_id,
            seller_api_key: required("DIGISELLER_SELLER_API_KEY")?.into(),
            supplier_key: required("DIGISELLER_SUPPLIER_KEY")?.into(),
            payment_time_offset,
            products,
        })
    }
}

pub(crate) fn label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

pub fn supplier_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub(crate) fn required(name: &str) -> Result<String> {
    let value = env::var(name).with_context(|| format!("Missing {name}"))?;
    ensure!(!value.trim().is_empty(), "{name} must be set");
    Ok(value)
}
