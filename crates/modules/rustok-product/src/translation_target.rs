use std::{
    collections::BTreeSet,
    sync::{Arc, LazyLock},
};

use async_trait::async_trait;
use rustok_api::{Action, PortContext, PortError, Resource, TenantLocale};
use rustok_core::{PermissionScope, SecurityContext};
use rustok_outbox_storage::idempotency::{self, Admission};
use rustok_translation_targets::{
    FieldKey, ListTranslationResourcesRequest, OpaqueCursor, OpaqueRevision, OwnerSlug,
    ReadTranslationResourceRequest, ResourceId, ResourceKind, TranslationApplicationReceipt,
    TranslationDataClassification, TranslationFieldDescriptor, TranslationFieldSnapshot,
    TranslationPatchRequest, TranslationPatchValidation, TranslationResourceIdentity,
    TranslationResourceLifecycle, TranslationResourcePage, TranslationResourceSnapshot,
    TranslationResourceSummary, TranslationStrategy, TranslationTargetCapability,
    TranslationTargetChange, TranslationTargetChangePage, TranslationTargetChangesRequest,
    TranslationTargetProgressFacts, TranslationTargetProgressRequest, TranslationTargetProvider,
    TranslationTargetProviderDescriptor, TranslationValueProfile,
    provider_support::{
        contract_validation_error, field_hash, merged_patch_values,
        normalize_optional_target_value, read_request_from_patch, required_target_value,
        validate_patch_against_snapshot, validation_to_port_error,
    },
    validate_translation_apply_context, validate_translation_read_context,
};
use uuid::Uuid;

use crate::{
    CatalogService, CommerceError, ProductTranslationExactLocaleApply,
    ProductTranslationExactLocaleApplyReceipt, ProductTranslationExactLocaleError,
    ProductTranslationExactLocaleRecord, ProductTranslationExactLocaleSnapshot,
    ProductTranslationExactResourceSummary,
    dto::ProductTranslationInput,
    entities::product::ProductStatus,
    services::{
        catalog::ProductTranslationChangeLifecycle, fail_product_operation_receipt,
        with_product_operation_receipt,
    },
};

const TRANSLATION_OWNER_SLUG: &str = "product";
const TRANSLATION_RESOURCE_KIND: &str = "product";
const OPERATION_APPLY_PATCH: &str = "translation_target_apply_patch";
const REQUIRED_TRANSLATION_FIELD_COUNT: u64 = 2;
const OPTIONAL_TRANSLATION_FIELD_COUNT: u64 = 3;
fn change_cursor(through: u64, after: u64) -> Result<OpaqueCursor, PortError> {
    crate::translation_change_cursor::encode(
        through,
        after,
        "product.translation_change_cursor_invalid",
        "Product translation change cursor bounds are invalid",
    )
}

fn parse_change_cursor(cursor: &OpaqueCursor) -> Result<(u64, u64), PortError> {
    crate::translation_change_cursor::decode(
        cursor,
        "product.translation_change_cursor_invalid",
        "Product translation change cursor is invalid",
        "Product translation change cursor bounds are invalid",
    )
}

fn translation_fields(
    source: &ProductTranslationExactLocaleRecord,
    target: Option<&ProductTranslationExactLocaleRecord>,
) -> Result<Vec<TranslationFieldSnapshot>, PortError> {
    [
        (
            "title",
            source.title.as_str(),
            target.map(|value| value.title.as_str()),
            TranslationValueProfile::PlainText,
            TranslationStrategy::Translate,
            true,
            true,
            Some(255),
        ),
        (
            "handle",
            source.handle.as_str(),
            target.map(|value| value.handle.as_str()),
            TranslationValueProfile::Slug,
            TranslationStrategy::TransliterateWithReview,
            true,
            false,
            Some(255),
        ),
        (
            "description",
            source.description.as_deref().unwrap_or_default(),
            target.and_then(|value| value.description.as_deref()),
            TranslationValueProfile::PlainText,
            TranslationStrategy::Translate,
            false,
            true,
            None,
        ),
        (
            "meta_title",
            source.meta_title.as_deref().unwrap_or_default(),
            target.and_then(|value| value.meta_title.as_deref()),
            TranslationValueProfile::SeoText,
            TranslationStrategy::Translate,
            false,
            true,
            Some(255),
        ),
        (
            "meta_description",
            source.meta_description.as_deref().unwrap_or_default(),
            target.and_then(|value| value.meta_description.as_deref()),
            TranslationValueProfile::SeoText,
            TranslationStrategy::Translate,
            false,
            true,
            Some(500),
        ),
    ]
    .into_iter()
    .map(
        |(key, source_value, target_value, profile, strategy, required, ai_export_allowed, max)| {
            Ok(TranslationFieldSnapshot {
                descriptor: TranslationFieldDescriptor {
                    key: field_key_or_invariant(key)?,
                    profile,
                    strategy,
                    classification: TranslationDataClassification::Public,
                    required,
                    ai_export_allowed,
                    max_characters: max,
                    preserves_whitespace: false,
                },
                source_value: source_value.to_string(),
                exact_target_value: target_value.map(str::to_string),
                source_hash: field_hash(source_value),
                protected_tokens: Vec::new(),
            })
        },
    )
    .collect()
}

fn merged_target(
    request: &TranslationPatchRequest,
    snapshot: &TranslationResourceSnapshot,
) -> Result<ProductTranslationInput, PortError> {
    let mut values = merged_patch_values(request, snapshot);
    let title = required_target_value(values.remove("title").flatten(), "title")?;
    let handle = required_target_value(values.remove("handle").flatten(), "handle")?;
    let description = values
        .remove("description")
        .flatten()
        .and_then(normalize_optional_target_value);
    let meta_title = values
        .remove("meta_title")
        .flatten()
        .and_then(normalize_optional_target_value);
    let meta_description = values
        .remove("meta_description")
        .flatten()
        .and_then(normalize_optional_target_value);
    Ok(ProductTranslationInput {
        locale: request.target_locale.as_str().to_string(),
        title,
        handle: Some(handle),
        description,
        meta_title,
        meta_description,
    })
}

fn decode_owner_receipt(
    value: serde_json::Value,
) -> Result<ProductTranslationExactLocaleApplyReceipt, PortError> {
    serde_json::from_value(value).map_err(|error| {
        PortError::invariant_violation("outbox.operation_receipt_corrupt", error.to_string())
    })
}

fn application_receipt(
    owner_receipt: &ProductTranslationExactLocaleApplyReceipt,
    request: &TranslationPatchRequest,
) -> Result<TranslationApplicationReceipt, PortError> {
    let operation_id = owner_receipt.operation_id.ok_or_else(|| {
        PortError::invariant_violation(
            "product.translation_receipt_identity_missing",
            "Product translation owner receipt is missing its operation identity",
        )
    })?;
    Ok(TranslationApplicationReceipt {
        provider_receipt_id: format!("product:{operation_id}"),
        resource_revision: opaque_revision(
            owner_receipt.resource_revision.clone(),
            "resource_revision",
        )?,
        target_revision: opaque_revision(owner_receipt.target_revision.clone(), "target_revision")?,
        applied_field_keys: request
            .fields
            .iter()
            .map(|field| field.key.clone())
            .collect(),
    })
}

fn opaque_revision(value: String, field: &'static str) -> Result<OpaqueRevision, PortError> {
    OpaqueRevision::new(value).map_err(|error| {
        PortError::invariant_violation(
            "product.translation_revision_invalid",
            format!("Product {field} is invalid: {error}"),
        )
    })
}

fn product_translation_error_to_port_error(error: ProductTranslationExactLocaleError) -> PortError {
    match error {
        ProductTranslationExactLocaleError::SourceLocaleNotFound { .. } => PortError::not_found(
            "product.translation_source_not_found",
            "Exact source Product locale was not found",
        ),
        ProductTranslationExactLocaleError::TargetLocaleMissingAfterApply { .. } => {
            PortError::invariant_violation(
                "product.translation_owner_invariant",
                "Product exact target locale is missing after owner apply",
            )
        }
        ProductTranslationExactLocaleError::RevisionConflict { .. } => PortError::conflict(
            "product.translation_revision_conflict",
            "Product translation state conflicts with the requested mutation",
        ),
        ProductTranslationExactLocaleError::Commerce(error) => product_error_to_port_error(error),
    }
}

fn product_error_to_port_error(error: CommerceError) -> PortError {
    match error {
        CommerceError::Database(_) => PortError::unavailable(
            "product.translation_owner_unavailable",
            "Product translation storage is temporarily unavailable",
        ),
        CommerceError::ProductNotFound(_)
        | CommerceError::VariantNotFound(_)
        | CommerceError::ImageNotFound(_) => PortError::not_found(
            "product.translation_resource_not_found",
            "Product translation resource was not found",
        ),
        CommerceError::DuplicateHandle { .. } | CommerceError::DuplicateSku(_) => {
            PortError::conflict(
                "product.translation_owner_conflict",
                "Product state conflicts with the requested translation mutation",
            )
        }
        CommerceError::Validation(_) | CommerceError::NoVariants => PortError::validation(
            "product.translation_owner_validation",
            "Product rejected the translation mutation",
        ),
        CommerceError::CannotDeletePublished | CommerceError::CannotDeleteOnlyVariant => {
            PortError::conflict(
                "product.translation_owner_conflict",
                "Product state conflicts with the requested translation mutation",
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

#[cfg(test)]
mod tests {
    use super::*;

    fn record(locale: &str, title: &str) -> ProductTranslationExactLocaleRecord {
        ProductTranslationExactLocaleRecord {
            locale: locale.to_string(),
            title: title.to_string(),
            handle: format!("{}-handle", locale),
            description: Some(format!("{title} description")),
            meta_title: Some(format!("{title} meta")),
            meta_description: None,
        }
    }

    #[test]
    fn descriptor_claims_only_implemented_product_capabilities() {
        let descriptor = ProductTranslationTargetProvider::descriptor_value();
        assert_eq!(descriptor.owner_slug.as_str(), "product");
        assert_eq!(descriptor.resource_kind.as_str(), "product");
        assert_eq!(
            descriptor.capabilities,
            BTreeSet::from([
                TranslationTargetCapability::ListResources,
                TranslationTargetCapability::ReadExactResource,
                TranslationTargetCapability::AggregateProgress,
                TranslationTargetCapability::ValidatePatch,
                TranslationTargetCapability::ApplyPatch,
                TranslationTargetCapability::ChangeCursor,
            ])
        );
        assert_eq!(
            descriptor.read_permission_floor,
            BTreeSet::from(["products:read".to_string()])
        );
        assert_eq!(
            descriptor.apply_permission_floor,
            BTreeSet::from(["products:update".to_string()])
        );
    }

    #[test]
    fn product_fields_expose_reviewed_handle_and_bounded_seo_metadata() {
        let source = record("en", "Product");
        let fields = translation_fields(&source, None).expect("translation fields");
        assert_eq!(fields.len(), 5);
        assert_eq!(
            fields
                .iter()
                .filter(|field| field.descriptor.required)
                .count() as u64,
            REQUIRED_TRANSLATION_FIELD_COUNT
        );
        assert_eq!(
            fields
                .iter()
                .filter(|field| !field.descriptor.required)
                .count() as u64,
            OPTIONAL_TRANSLATION_FIELD_COUNT
        );
        let handle = fields
            .iter()
            .find(|field| field.descriptor.key.as_str() == "handle")
            .expect("handle field");
        assert_eq!(handle.descriptor.profile, TranslationValueProfile::Slug);
        assert_eq!(
            handle.descriptor.strategy,
            TranslationStrategy::TransliterateWithReview
        );
        assert!(handle.descriptor.required);
        assert!(!handle.descriptor.ai_export_allowed);
        let meta_description = fields
            .iter()
            .find(|field| field.descriptor.key.as_str() == "meta_description")
            .expect("meta description field");
        assert_eq!(meta_description.descriptor.max_characters, Some(500));
    }

    #[test]
    fn change_cursor_round_trips_bounded_and_tail_positions() {
        let bounded = change_cursor(9, 4).expect("bounded cursor");
        assert_eq!(
            parse_change_cursor(&bounded).expect("bounded parse"),
            (9, 4)
        );
        let tail = change_cursor(9, 9).expect("tail cursor");
        assert_eq!(parse_change_cursor(&tail).expect("tail parse"), (9, 9));
    }

    #[test]
    fn change_cursor_rejects_invalid_bounds() {
        let zero = OpaqueCursor::new("0:0").expect("opaque cursor");
        assert!(parse_change_cursor(&zero).is_err());
        let reversed = OpaqueCursor::new("3:4").expect("opaque cursor");
        assert!(parse_change_cursor(&reversed).is_err());
        let wrong_version = OpaqueCursor::new("v1:4:4").expect("opaque cursor");
        assert!(parse_change_cursor(&wrong_version).is_err());
    }

    #[test]
    fn change_lifecycle_maps_owner_delete_evidence() {
        assert_eq!(
            translation_change_lifecycle(ProductTranslationChangeLifecycle::Deleted),
            TranslationResourceLifecycle::Deleted
        );
        assert_eq!(
            translation_change_lifecycle(ProductTranslationChangeLifecycle::Archived),
            TranslationResourceLifecycle::Archived
        );
    }
}
