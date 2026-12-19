//! # RusToK Commerce Storefront
//!
//! Leptos storefront UI package for the `rustok-commerce` module.
//! Provides checkout workspace, shipping selection orchestration, and commerce views.

#![recursion_limit = "512"]

mod core;
mod i18n;
mod model;
mod transport;
mod ui;

#[cfg(feature = "ssr")]
pub use rustok_commerce::storefront_shop_routes::{DEFAULT_SHOP_SEGMENT, ShopLocaleRoute};
#[cfg(feature = "ssr")]
pub use transport::read_admitted_shop_routes;
pub use ui::{CommerceView, ShopHome, shop_home_title};

#[cfg(test)]
mod contract_tests;
