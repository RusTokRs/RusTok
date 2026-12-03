use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{Action, PortContext, PortError, Resource};
use rustok_core::{PermissionScope, SecurityContext};
use rustok_translation_targets::{
    ListTranslationResourcesRequest, OpaqueCursor, OpaqueRevision, OwnerSlug,
    ReadTranslationResourceRequest, ResourceId, ResourceKind, TranslationApplicationReceipt,
    TranslationPatchRequest, TranslationPatchValidation, TranslationResourceIdentity,
    TranslationResourceLifecycle, TranslationResourcePage, TranslationResourceSnapshot,
    TranslationTargetCapability, TranslationTargetChange, TranslationTargetChangePage,
    TranslationTargetChangesRequest, TranslationTargetProgressFacts,
    TranslationTargetProgressRequest, TranslationTargetProvider,
    TranslationTargetProviderDescriptor, provider_support::contract_validation_error,
    validate_translation_read_context,
};
use uuid::Uuid;

use crate::{
    CatalogService, CommerceError, ProductImageTranslationExactLocaleError,
    image_translation_target, services::catalog::ProductImageTranslationChangeLifecycle,
};

const TRANSLATION_OWNER_SLUG: &str = "product";
const TRANSLATION_RESOURCE_KIND: &str = "image";
fn change_cursor(through: u64, after: u64) -> Result<OpaqueCursor, PortError> {
    crate::translation_change_cursor::encode(
        through,
        after,
        "product.image_translation_change_cursor_invalid",
        "Product Image translation change cursor bounds are invalid",
    )
}

fn parse_change_cursor(cursor: &OpaqueCursor) -> Result<(u64, u64), PortError> {
    crate::translation_change_cursor::decode(
        cursor,
        "product.image_translation_change_cursor_invalid",
        "Product Image translation change cursor is invalid",
        "Product Image translation change cursor bounds are invalid",
    )
}

fn opaque_revision(value: String, field: &'static str) -> Result<OpaqueRevision, PortError> {
    OpaqueRevision::new(value).map_err(|error| {
        PortError::invariant_violation(
            "product.image_translation_revision_invalid",
            format!("Product Image {field} is invalid: {error}"),
        )
    })
}

fn image_translation_error_to_port_error(
    error: ProductImageTranslationExactLocaleError,
) -> PortError {
    match error {
        ProductImageTranslationExactLocaleError::ImageNotFound(_) => PortError::not_found(
            "product.image_translation_resource_not_found",
            "Product Image translation resource was not found",
        ),
        ProductImageTranslationExactLocaleError::SourceLocaleNotFound { .. } => {
            PortError::not_found(
                "product.image_translation_source_not_found",
                "Exact source Product Image locale was not found",
            )
        }
        ProductImageTranslationExactLocaleError::TargetLocaleMissingAfterApply { .. } => {
            PortError::invariant_violation(
                "product.image_translation_owner_invariant",
                "Product Image exact target locale is missing after owner apply",
            )
        }
        ProductImageTranslationExactLocaleError::RevisionConflict { .. } => PortError::conflict(
            "product.image_translation_revision_conflict",
            "Product Image translation state conflicts with the request",
        ),
        ProductImageTranslationExactLocaleError::Commerce(error) => {
            product_error_to_port_error(error)
        }
    }
}

fn product_error_to_port_error(error: CommerceError) -> PortError {
    match error {
        CommerceError::Database(_) => PortError::unavailable(
            "product.image_translation_owner_unavailable",
            "Product Image translation storage is temporarily unavailable",
        ),
        CommerceError::ProductNotFound(_)
        | CommerceError::VariantNotFound(_)
        | CommerceError::ImageNotFound(_) => PortError::not_found(
            "product.image_translation_resource_not_found",
            "Product Image translation resource was not found",
        ),
        CommerceError::DuplicateHandle { .. } | CommerceError::DuplicateSku(_) => {
            PortError::conflict(
                "product.image_translation_owner_conflict",
                "Product state conflicts with the Image translation request",
            )
        }
        CommerceError::Validation(_) | CommerceError::NoVariants => PortError::validation(
            "product.image_translation_owner_validation",
            "Product rejected the Image translation request",
        ),
        CommerceError::CannotDeletePublished | CommerceError::CannotDeleteOnlyVariant => {
            PortError::conflict(
                "product.image_translation_owner_conflict",
                "Product state conflicts with the Image translation request",
            )
        }
        CommerceError::InventoryDeletionBlocked(blocker) => {
            crate::error::inventory_deletion_port_error(&blocker)
        }
        CommerceError::InventoryQuantityBlocked(blocker) => {
            crate::error::inventory_quantity_port_error(&blocker)
        }
        CommerceError::Core(error) => crate::error::core_port_error(&error),
        CommerceError::Conflict(_) | CommerceError::VariantAxisPolicyConflict(_) => {
            PortError::conflict(
                "product.conflict",
                "product request conflicts with the current state",
            )
        }
    }
}
