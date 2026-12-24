//! Published Marketplace Seller owner contracts, independent of storage.
pub mod dto;
pub mod operational;
pub mod ports;
pub use dto::*;
pub use operational::*;
pub use ports::*;

pub const MARKETPLACE_SELLER_MODULE_SLUG: &str = "marketplace_seller";
