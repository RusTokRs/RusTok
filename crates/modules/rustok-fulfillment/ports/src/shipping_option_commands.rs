use std::sync::Arc;

use async_trait::async_trait;
use rust_decimal::Decimal;
use rustok_api::{PortContext, PortError, TenantLocale};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;
use validator::{Validate, ValidationError};

use crate::ShippingOptionResponse;

fn deserialize_tenant_locale<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    TenantLocale::new(&raw)
        .map(TenantLocale::into_inner)
        .map_err(|error| serde::de::Error::custom(error.to_string()))
}

fn validate_tenant_locale(locale: &str) -> Result<(), ValidationError> {
    match TenantLocale::new(locale) {
        Ok(canonical) if canonical.as_str() == locale => Ok(()),
        _ => Err(ValidationError::new("tenant_locale")),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct CreateShippingOptionInput {
    #[validate(length(min = 1, message = "At least one translation required"))]
    #[validate(nested)]
    pub translations: Vec<ShippingOptionTranslationInput>,
    #[validate(length(equal = 3))]
    pub currency_code: String,
    pub amount: Decimal,
    #[validate(length(min = 1, max = 100))]
    pub provider_id: Option<String>,
    pub allowed_shipping_profile_slugs: Option<Vec<String>>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct UpdateShippingOptionInput {
    #[validate(nested)]
    pub translations: Option<Vec<ShippingOptionTranslationInput>>,
    #[validate(length(max = 128))]
    pub expected_translation_revision: Option<String>,
    #[validate(length(equal = 3))]
    pub currency_code: Option<String>,
    pub amount: Option<Decimal>,
    #[validate(length(min = 1, max = 100))]
    pub provider_id: Option<String>,
    pub allowed_shipping_profile_slugs: Option<Vec<String>>,
    pub metadata: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ShippingOptionTranslationInput {
    #[serde(deserialize_with = "deserialize_tenant_locale")]
    #[validate(custom(function = "validate_tenant_locale"))]
    pub locale: String,
    #[validate(length(min = 1, max = 120))]
    pub name: String,
}

/// Trusted Fulfillment owner operations for administrative shipping option writes.
///
/// An implementation must honor the trusted tenant and operation grant, deadline,
/// and caller idempotency key. The owner must settle the mutation, receipt, and
/// translation journal atomically. Replays return the retained result; changed
/// operation or payload for a consumed key returns a conflict. An unknown outcome
/// must not be retried against another authority.
#[async_trait]
pub trait ShippingOptionAdminCommandPort: Send + Sync {
    async fn create_shipping_option(
        &self,
        context: PortContext,
        request: CreateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError>;

    async fn update_shipping_option(
        &self,
        context: PortContext,
        request: UpdateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError>;

    async fn deactivate_shipping_option(
        &self,
        context: PortContext,
        request: DeactivateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError>;

    async fn reactivate_shipping_option(
        &self,
        context: PortContext,
        request: ReactivateAdminShippingOptionRequest,
    ) -> Result<ShippingOptionResponse, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateAdminShippingOptionRequest {
    pub input: CreateShippingOptionInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateAdminShippingOptionRequest {
    pub shipping_option_id: Uuid,
    pub input: UpdateShippingOptionInput,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeactivateAdminShippingOptionRequest {
    pub shipping_option_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReactivateAdminShippingOptionRequest {
    pub shipping_option_id: Uuid,
}

/// One explicitly selected native writer for all four administrative commands.
#[derive(Clone, Default)]
pub struct ShippingOptionAdminCommandBinding {
    writer: Option<Arc<dyn ShippingOptionAdminCommandPort>>,
}

impl ShippingOptionAdminCommandBinding {
    pub fn register(
        &mut self,
        writer: Arc<dyn ShippingOptionAdminCommandPort>,
    ) -> Result<(), PortError> {
        if self.writer.is_some() {
            return Err(PortError::conflict(
                "fulfillment.shipping_option_writer_already_registered",
                "The shipping option command slot already has a writer",
            ));
        }
        self.writer = Some(writer);
        Ok(())
    }

    pub fn writer(&self) -> Option<Arc<dyn ShippingOptionAdminCommandPort>> {
        self.writer.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shipping_translation_deserialization_canonicalizes_tenant_locale() {
        let input: ShippingOptionTranslationInput = serde_json::from_value(json!({
            "locale": " zh_hant_tw ",
            "name": "Express"
        }))
        .expect("valid tenant locale");

        assert_eq!(input.locale, "zh-Hant-TW");
    }

    #[test]
    fn shipping_translation_deserialization_rejects_storage_only_und() {
        let result = serde_json::from_value::<ShippingOptionTranslationInput>(json!({
            "locale": "und",
            "name": "Express"
        }));

        assert!(result.is_err());
    }

    #[test]
    fn shipping_translation_validation_rejects_direct_und() {
        let input = ShippingOptionTranslationInput {
            locale: "und".to_string(),
            name: "Express".to_string(),
        };

        assert!(input.validate().is_err());
    }

    #[test]
    fn shipping_translation_validation_rejects_noncanonical_direct_locale() {
        let input = ShippingOptionTranslationInput {
            locale: "zh_hant_tw".to_string(),
            name: "Express".to_string(),
        };

        assert!(input.validate().is_err());
    }
}

mod registered;

/// Selected public writer binding, independent of the embedded owner runtime.
#[derive(Clone)]
pub struct ShippingOptionAdminCommandRuntime {
    command_port: Arc<dyn ShippingOptionAdminCommandPort>,
}

impl ShippingOptionAdminCommandRuntime {
    pub fn new(command_port: Arc<dyn ShippingOptionAdminCommandPort>) -> Self {
        Self { command_port }
    }

    pub fn from_module_writer(writer: Arc<dyn ShippingOptionAdminCommandPort>) -> Self {
        Self::new(Arc::new(registered::RegisteredShippingOptionWriter(writer)))
    }

    pub fn unavailable() -> Self {
        Self::new(Arc::new(registered::WithheldShippingOptionWriter))
    }

    pub fn command_port(&self) -> Arc<dyn ShippingOptionAdminCommandPort> {
        self.command_port.clone()
    }
}
