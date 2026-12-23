//! # RusToK Product Bundles Module
//!
//! Provides product bundles, kits, configurable sets, item-level discounts,
//! localized translations, and durable caller idempotency derivations.

#[cfg(feature = "server")]
use sha2::{Digest, Sha256};
#[cfg(feature = "server")]
use uuid::Uuid;

#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
pub mod services;

#[cfg(feature = "server")]
pub use dto::{
    BundleDto, BundleFilter, BundleItemDto, BundleItemInput, BundleListResponse,
    BundleTranslationDto, BundleTranslationInput, BundleTranslationUpdateInput, CreateBundleInput,
    UpdateBundleInput,
};
#[cfg(feature = "server")]
pub use error::{BundleError, BundleResult};
#[cfg(feature = "server")]
pub use ports::BundlePort;
#[cfg(feature = "server")]
pub use services::{
    ADD_BUNDLE_ITEM_OPERATION, BundleCommandContext, BundleCommandError, BundleService,
    CREATE_BUNDLE_OPERATION, DELETE_BUNDLE_OPERATION, PRODUCT_BUNDLE_OWNER_SLUG,
    REMOVE_BUNDLE_ITEM_OPERATION, UPDATE_BUNDLE_OPERATION, bundle_command_error,
};

/// Stable namespace for caller keys accepted by every Product Bundle ingress.
///
/// Kept compatible with the initial Commerce GraphQL namespace so existing retries retain their
/// receipt identity as native and GraphQL adapters converge on this owner helper.
#[cfg(feature = "server")]
pub const BUNDLE_CALLER_IDEMPOTENCY_NAMESPACE: &str = "commerce-graphql-bundle";

/// Derives the owner receipt identity for a caller-supplied Bundle command key.
///
/// This deployed Product Bundle namespace deliberately retains its original digest framing:
/// receipt keys are durable, so switching the formula would orphan in-flight and replayable
/// Commerce GraphQL receipts after an upgrade. A transition to a newly framed key must support
/// both receipt identities atomically rather than silently replacing this formula. Callers must
/// validate the caller key (non-empty, bounded length) before calling this.
#[cfg(feature = "server")]
pub fn scoped_caller_idempotency_key(
    tenant_id: Uuid,
    user_id: Uuid,
    operation: &str,
    subject_id: Option<Uuid>,
    caller_key: &str,
) -> String {
    let mut digest = Sha256::new();
    digest.update(tenant_id.as_bytes());
    digest.update(user_id.as_bytes());
    digest.update(operation.as_bytes());
    if let Some(subject_id) = subject_id {
        digest.update(subject_id.as_bytes());
    }
    digest.update(caller_key.trim().as_bytes());
    format!(
        "{BUNDLE_CALLER_IDEMPOTENCY_NAMESPACE}:{operation}:{}",
        hex::encode(digest.finalize())
    )
}

#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub use module::ProductBundlesModule;

#[cfg(test)]
#[cfg(feature = "server")]
mod contract_tests;

#[cfg(test)]
#[cfg(feature = "server")]
mod tests {
    use super::scoped_caller_idempotency_key;
    use uuid::Uuid;

    #[test]
    fn deployed_bundle_receipt_key_formula_stays_stable() {
        let key = scoped_caller_idempotency_key(
            Uuid::from_u128(0x11111111111111111111111111111111),
            Uuid::from_u128(0x22222222222222222222222222222222),
            "add_bundle_item",
            Some(Uuid::from_u128(0x33333333333333333333333333333333)),
            " retry-123 ",
        );

        assert_eq!(
            key,
            "commerce-graphql-bundle:add_bundle_item:a4bb27f8e41e57f2b7697f53acfe3503b0d8649acdd9ab1f1faba7e769f11740"
        );
    }
}

/// Concrete handle types for a host-selected, co-located Product reference proof.
#[cfg(feature = "server")]
pub type NativeProductStructuralReferencePort =
    dyn rustok_product_ports::ProductStructuralReferencePort<
            Transaction = sea_orm::DatabaseTransaction,
            StorageError = sea_orm::DbErr,
        >;
