//! # RusToK Brand Module
//!
//! Provides brand catalogs, manufacturer metadata, media asset attachments,
//! localized translations, and brand category scoping.

pub mod dto;
mod entities;
pub mod error;
mod logo;
pub mod migrations;
pub mod module;
pub mod ports;
pub mod services;

pub use dto::{
    BrandCategoryDto, BrandDto, BrandFilter, BrandListResponse, BrandTranslationDto,
    BrandTranslationInput, CreateBrandInput, StorefrontBrandDirectory, StorefrontBrandOption,
    UpdateBrandInput,
};
pub use error::{BrandError, BrandResult};
pub use logo::brand_logo_public_url;
pub use module::BrandModule;
pub use ports::{BrandPort, BrandReadPort};
pub use services::{BrandService, in_process_brand_reference_port};

#[cfg(test)]
mod tests;
