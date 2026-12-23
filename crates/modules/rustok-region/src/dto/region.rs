use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use validator::Validate;

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct CreateRegionInput {
    #[validate(length(min = 1, message = "At least one translation required"))]
    #[validate(nested)]
    pub translations: Vec<RegionTranslationInput>,
    #[validate(length(equal = 3))]
    pub currency_code: String,
    pub tax_provider_id: Option<String>,
    pub tax_rate: Decimal,
    pub tax_included: bool,
    #[validate(nested)]
    pub country_tax_policies: Option<Vec<RegionCountryTaxPolicyInput>>,
    pub countries: Vec<String>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, Default, ToSchema)]
pub struct UpdateRegionInput {
    #[validate(nested)]
    pub translations: Option<Vec<RegionTranslationInput>>,
    #[validate(length(equal = 3))]
    pub currency_code: Option<String>,
    pub tax_provider_id: Option<Option<String>>,
    pub tax_rate: Option<Decimal>,
    pub tax_included: Option<bool>,
    #[validate(nested)]
    pub country_tax_policies: Option<Vec<RegionCountryTaxPolicyInput>>,
    pub countries: Option<Vec<String>>,
    pub metadata: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct RegionTranslationInput {
    #[validate(length(min = 2, max = 32))]
    pub locale: String,
    #[validate(length(min = 1, max = 100))]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct RegionCountryTaxPolicyInput {
    #[validate(length(equal = 2))]
    pub country_code: String,
    pub tax_rate: Decimal,
    pub tax_included: bool,
}

pub use rustok_region_ports::{
    RegionCountryTaxPolicyResponse, RegionResponse, RegionTranslationResponse,
};
