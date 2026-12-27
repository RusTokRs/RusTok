use std::sync::Arc;

use rustok_api::{PortContext, PortError};
use rustok_fulfillment_ports::{
    ListAllShippingOptionProjectionsRequest, ListShippingOptionProjectionsRequest,
    ReadShippingOptionProjectionRequest, ShippingOptionAdminReadPort, ShippingOptionReadPort,
    ShippingOptionResponse,
};
use uuid::Uuid;

pub(super) struct WithheldShippingOptionReads;

fn withheld() -> PortError {
    PortError::unavailable(
        "fulfillment.shipping_option_read_unavailable",
        "Shipping option reader is unavailable",
    )
}

#[async_trait::async_trait]
impl ShippingOptionReadPort for WithheldShippingOptionReads {
    async fn list_shipping_option_projections(
        &self,
        _: PortContext,
        _: ListShippingOptionProjectionsRequest,
    ) -> Result<Vec<ShippingOptionResponse>, PortError> {
        Err(withheld())
    }
    async fn read_shipping_option_projection(
        &self,
        _: PortContext,
        _: ReadShippingOptionProjectionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        Err(withheld())
    }
}

#[async_trait::async_trait]
impl ShippingOptionAdminReadPort for WithheldShippingOptionReads {
    async fn list_all_shipping_option_projections(
        &self,
        _: PortContext,
        _: ListAllShippingOptionProjectionsRequest,
    ) -> Result<Vec<ShippingOptionResponse>, PortError> {
        Err(withheld())
    }
}

/// Treat an inconsistent owner reply as a failed read, not an empty or partial catalog.
pub(super) struct ScopedShippingOptionReads {
    pub(super) storefront: Arc<dyn ShippingOptionReadPort>,
    pub(super) admin: Arc<dyn ShippingOptionAdminReadPort>,
}

fn tenant_id(context: &PortContext) -> Result<Uuid, PortError> {
    Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "commerce.shipping_option_tenant_invalid",
                "Shipping option reads require a valid tenant",
            )
        })
}

fn projection_mismatch() -> PortError {
    PortError::invariant_violation(
        "commerce.shipping_option_projection_mismatch",
        "Shipping option owner returned an unrelated projection",
    )
}

fn checked_options(
    tenant_id: Uuid,
    options: Vec<ShippingOptionResponse>,
) -> Result<Vec<ShippingOptionResponse>, PortError> {
    if options
        .iter()
        .any(|row| row.tenant_id != tenant_id || row.id.is_nil())
    {
        return Err(projection_mismatch());
    }
    Ok(options)
}

#[async_trait::async_trait]
impl ShippingOptionReadPort for ScopedShippingOptionReads {
    async fn list_shipping_option_projections(
        &self,
        context: PortContext,
        request: ListShippingOptionProjectionsRequest,
    ) -> Result<Vec<ShippingOptionResponse>, PortError> {
        let tenant_id = tenant_id(&context)?;
        let options = self
            .storefront
            .list_shipping_option_projections(context, request)
            .await?;
        checked_options(tenant_id, options)
    }

    async fn read_shipping_option_projection(
        &self,
        context: PortContext,
        request: ReadShippingOptionProjectionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        let tenant_id = tenant_id(&context)?;
        let requested_id = request.shipping_option_id;
        if requested_id.is_nil() {
            return Err(PortError::validation(
                "fulfillment.shipping_option_id_nil",
                "shipping option id cannot be nil",
            ));
        }
        let option = self
            .storefront
            .read_shipping_option_projection(context, request)
            .await?;
        if option.id != requested_id || option.tenant_id != tenant_id {
            return Err(projection_mismatch());
        }
        Ok(option)
    }
}

#[async_trait::async_trait]
impl ShippingOptionAdminReadPort for ScopedShippingOptionReads {
    async fn list_all_shipping_option_projections(
        &self,
        context: PortContext,
        request: ListAllShippingOptionProjectionsRequest,
    ) -> Result<Vec<ShippingOptionResponse>, PortError> {
        let tenant_id = tenant_id(&context)?;
        let options = self
            .admin
            .list_all_shipping_option_projections(context, request)
            .await?;
        checked_options(tenant_id, options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphql_runtime::CommerceShippingOptionReadRuntime;

    struct Owner {
        single: ShippingOptionResponse,
        catalog: Vec<ShippingOptionResponse>,
    }

    #[async_trait::async_trait]
    impl ShippingOptionReadPort for Owner {
        async fn list_shipping_option_projections(
            &self,
            _: PortContext,
            _: ListShippingOptionProjectionsRequest,
        ) -> Result<Vec<ShippingOptionResponse>, PortError> {
            Ok(self.catalog.clone())
        }

        async fn read_shipping_option_projection(
            &self,
            _: PortContext,
            _: ReadShippingOptionProjectionRequest,
        ) -> Result<ShippingOptionResponse, PortError> {
            Ok(self.single.clone())
        }
    }

    #[async_trait::async_trait]
    impl ShippingOptionAdminReadPort for Owner {
        async fn list_all_shipping_option_projections(
            &self,
            _: PortContext,
            _: ListAllShippingOptionProjectionsRequest,
        ) -> Result<Vec<ShippingOptionResponse>, PortError> {
            Ok(self.catalog.clone())
        }
    }

    #[tokio::test]
    async fn shipping_option_ports_reject_inconsistent_owner_projections() {
        let tenant_id = Uuid::new_v4();
        let valid = ShippingOptionResponse {
            id: Uuid::new_v4(),
            tenant_id,
            name: "Standard".into(),
            currency_code: "EUR".into(),
            amount: rust_decimal::Decimal::ONE,
            provider_id: "manual".into(),
            active: true,
            allowed_shipping_profile_slugs: None,
            metadata: serde_json::json!({}),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            requested_locale: None,
            effective_locale: None,
            available_locales: Vec::new(),
            translation_revision: String::new(),
            translations: Vec::new(),
        };
        let context = || {
            PortContext::new(
                tenant_id.to_string(),
                rustok_api::PortActor::service("shipping-check"),
                "en",
                "test",
            )
        };
        let request = || ReadShippingOptionProjectionRequest {
            shipping_option_id: valid.id,
            requested_locale: None,
            tenant_default_locale: None,
        };
        let compose = |single, catalog| {
            let owner = Arc::new(Owner { single, catalog });
            CommerceShippingOptionReadRuntime::new(owner.clone(), owner)
        };
        let runtime = compose(valid.clone(), vec![valid.clone()]);
        assert_eq!(
            runtime
                .shipping_option_read_port()
                .read_shipping_option_projection(context(), request())
                .await
                .unwrap()
                .id,
            valid.id
        );
        assert_eq!(
            runtime
                .shipping_option_admin_read_port()
                .list_all_shipping_option_projections(context(), Default::default())
                .await
                .unwrap()[0]
                .id,
            valid.id
        );

        for invalid in [
            ShippingOptionResponse {
                tenant_id: Uuid::new_v4(),
                ..valid.clone()
            },
            ShippingOptionResponse {
                id: Uuid::nil(),
                ..valid.clone()
            },
        ] {
            let runtime = compose(invalid.clone(), vec![valid.clone(), invalid]);
            let read = runtime.shipping_option_read_port();
            for error in [
                read.read_shipping_option_projection(context(), request())
                    .await
                    .unwrap_err(),
                read.list_shipping_option_projections(context(), Default::default())
                    .await
                    .unwrap_err(),
                runtime
                    .shipping_option_admin_read_port()
                    .list_all_shipping_option_projections(context(), Default::default())
                    .await
                    .unwrap_err(),
            ] {
                assert_eq!(error.kind, rustok_api::PortErrorKind::InvariantViolation);
                assert_eq!(error.code, "commerce.shipping_option_projection_mismatch");
            }
        }

        let wrong_option = ShippingOptionResponse {
            id: Uuid::new_v4(),
            ..valid.clone()
        };
        let runtime = compose(wrong_option, vec![valid.clone()]);
        assert_eq!(
            runtime
                .shipping_option_read_port()
                .read_shipping_option_projection(context(), request())
                .await
                .unwrap_err()
                .code,
            "commerce.shipping_option_projection_mismatch"
        );
        assert_eq!(
            runtime
                .shipping_option_read_port()
                .list_shipping_option_projections(context(), Default::default())
                .await
                .unwrap()[0]
                .id,
            valid.id
        );
    }
}
