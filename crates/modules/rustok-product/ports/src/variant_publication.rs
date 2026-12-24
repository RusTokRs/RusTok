//! Product-owned editorial publication for one exact SKU in one named channel.
//! This is not a buyer-admission, stock, pricing, active Channel or transaction proof.
use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductVariantPublicationRequest {
    pub variant_id: Uuid,
    pub channel_slug: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductVariantPublicationSnapshot {
    pub tenant_id: Uuid,
    pub product_id: Uuid,
    pub variant_id: Uuid,
    pub channel_slug: String,
    pub published_in_channel: bool,
}

/// A current observation from the selected owner. None means the exact SKU
/// is absent in the requested tenant; errors are never evidence of absence.
#[async_trait]
pub trait ProductVariantPublicationReadPort: Send + Sync {
    async fn read_variant_publication(
        &self,
        context: PortContext,
        request: ProductVariantPublicationRequest,
    ) -> Result<Option<ProductVariantPublicationSnapshot>, PortError>;
}

pub fn validate_variant_publication_request(
    context: &PortContext,
    request: &ProductVariantPublicationRequest,
) -> Result<Uuid, PortError> {
    context.require_policy(PortCallPolicy::read())?;
    let tenant = context
        .tenant_id
        .parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil());
    if request.variant_id.is_nil()
        || crate::channel_visibility::canonical_channel_slug(&request.channel_slug)
            .ok()
            .as_deref()
            != Some(request.channel_slug.as_str())
        || !context
            .deadline_ms
            .is_some_and(|ms| (1..=30_000).contains(&ms))
        || context.channel.as_deref() != Some(request.channel_slug.as_str())
    {
        return Err(invalid_scope());
    }
    tenant.ok_or_else(invalid_scope)
}

/// Reject substituted scope even if the returned observation is unpublished.
pub fn validate_variant_publication_response(
    context: &PortContext,
    request: &ProductVariantPublicationRequest,
    response: &ProductVariantPublicationSnapshot,
) -> Result<(), PortError> {
    let tenant = validate_variant_publication_request(context, request)?;
    if response.tenant_id != tenant
        || response.product_id.is_nil()
        || response.variant_id != request.variant_id
        || response.channel_slug != request.channel_slug
    {
        return Err(PortError::invariant_violation(
            "product.variant_publication_projection_invalid",
            "The Product owner returned an inconsistent publication observation",
        ));
    }
    Ok(())
}

fn invalid_scope() -> PortError {
    PortError::validation(
        "product.variant_publication_scope_invalid",
        "Publication requires an exact SKU, tenant, channel and bounded read deadline",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publication_observation_cannot_substitute_another_scope() {
        let context = PortContext::new(
            Uuid::from_u128(1).to_string(),
            rustok_api::PortActor::service("test"),
            "en",
            "publication",
        )
        .with_channel("web")
        .with_deadline(std::time::Duration::from_secs(2));
        let request = ProductVariantPublicationRequest {
            variant_id: Uuid::from_u128(2),
            channel_slug: "web".into(),
        };
        let proof = ProductVariantPublicationSnapshot {
            tenant_id: Uuid::from_u128(1),
            product_id: Uuid::from_u128(3),
            variant_id: request.variant_id,
            channel_slug: "web".into(),
            published_in_channel: false,
        };
        assert!(validate_variant_publication_response(&context, &request, &proof).is_ok());
        for wrong in [
            ProductVariantPublicationSnapshot {
                tenant_id: Uuid::from_u128(9),
                ..proof.clone()
            },
            ProductVariantPublicationSnapshot {
                product_id: Uuid::nil(),
                ..proof.clone()
            },
            ProductVariantPublicationSnapshot {
                variant_id: Uuid::from_u128(9),
                ..proof.clone()
            },
            ProductVariantPublicationSnapshot {
                channel_slug: "other".into(),
                ..proof.clone()
            },
        ] {
            assert!(validate_variant_publication_response(&context, &request, &wrong).is_err());
        }
        assert!(
            validate_variant_publication_request(&context.clone().with_channel("other"), &request)
                .is_err()
        );
        assert!(
            validate_variant_publication_request(
                &context,
                &ProductVariantPublicationRequest {
                    variant_id: Uuid::nil(),
                    ..request
                }
            )
            .is_err()
        );
    }
}
