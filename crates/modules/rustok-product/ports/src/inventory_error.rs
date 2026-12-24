//! Closed Inventory refusal policy owned by the portable Product contract.

fn inventory_deletion_error_policy(
    blocker: &crate::ProductInventoryDeletionBlocker,
) -> (rustok_api::PortErrorKind, &'static str, &'static str) {
    use crate::ProductInventoryDeletionBlocker;
    use rustok_api::PortErrorKind;
    match blocker {
        ProductInventoryDeletionBlocker::InvalidRequest => (
            PortErrorKind::Validation,
            "product.inventory_deletion_invalid",
            "PRODUCT_INVENTORY_DELETION_INVALID",
        ),
        ProductInventoryDeletionBlocker::LimitExceeded => (
            PortErrorKind::Validation,
            "product.inventory_deletion_limit",
            "PRODUCT_INVENTORY_DELETION_LIMIT",
        ),
        ProductInventoryDeletionBlocker::IdentityUnavailable => (
            PortErrorKind::InvariantViolation,
            "product.inventory_deletion_identity_unavailable",
            "PRODUCT_INVENTORY_DELETION_IDENTITY_UNAVAILABLE",
        ),
        ProductInventoryDeletionBlocker::StateUnverified => (
            PortErrorKind::InvariantViolation,
            "product.inventory_deletion_state_unverified",
            "PRODUCT_INVENTORY_DELETION_STATE_UNVERIFIED",
        ),
        ProductInventoryDeletionBlocker::IsolationUnsupported => (
            PortErrorKind::InvariantViolation,
            "product.inventory_deletion_isolation_unsupported",
            "PRODUCT_INVENTORY_DELETION_ISOLATION_UNSUPPORTED",
        ),
        ProductInventoryDeletionBlocker::HistoryPresent => (
            PortErrorKind::Conflict,
            "product.inventory_deletion_history_present",
            "PRODUCT_INVENTORY_DELETION_HISTORY_PRESENT",
        ),
        ProductInventoryDeletionBlocker::StockPresent => (
            PortErrorKind::Conflict,
            "product.inventory_deletion_stock_present",
            "PRODUCT_INVENTORY_DELETION_STOCK_PRESENT",
        ),
        ProductInventoryDeletionBlocker::ConcurrentChange => (
            PortErrorKind::Conflict,
            "product.inventory_deletion_changed",
            "PRODUCT_INVENTORY_DELETION_CHANGED",
        ),
    }
}

/// Safe finite Inventory-deletion classification for Product transport adapters.
pub fn inventory_deletion_port_error(
    blocker: &crate::ProductInventoryDeletionBlocker,
) -> rustok_api::PortError {
    let (kind, code, _) = inventory_deletion_error_policy(blocker);
    rustok_api::PortError::new(kind, code, blocker.message(), false)
}

pub fn inventory_deletion_error_code(
    blocker: &crate::ProductInventoryDeletionBlocker,
) -> &'static str {
    inventory_deletion_error_policy(blocker).1
}

/// Fixed public copy/code for a typed owner refusal, with no dependency rendering.
pub fn inventory_deletion_public_policy(
    blocker: &crate::ProductInventoryDeletionBlocker,
) -> (&'static str, &'static str, bool) {
    let (_, _, code) = inventory_deletion_error_policy(blocker);
    (blocker.message(), code, false)
}

/// Reconstruct known refusal copy from a closed owner code and its expected kind only.
/// Provider messages and retry advice are not public copy, receipts or no-effect proof.
pub fn inventory_deletion_public_failure(
    error: &rustok_api::PortError,
) -> Option<(&'static str, &'static str, bool)> {
    inventory_deletion_blocker(error)
        .as_ref()
        .map(inventory_deletion_public_policy)
}

pub fn inventory_deletion_blocker(
    error: &rustok_api::PortError,
) -> Option<crate::ProductInventoryDeletionBlocker> {
    crate::ProductInventoryDeletionBlocker::ALL
        .into_iter()
        .find(|blocker| {
            let (kind, code, _) = inventory_deletion_error_policy(blocker);
            error.kind == kind && error.code == code
        })
}

fn inventory_quantity_error_policy(
    blocker: &crate::ProductInventoryQuantityBlocker,
) -> (rustok_api::PortErrorKind, &'static str, &'static str) {
    use crate::ProductInventoryQuantityBlocker;
    let (code, public_code) = match blocker {
        ProductInventoryQuantityBlocker::InvalidRequest => (
            "product.inventory_quantity_invalid",
            "PRODUCT_INVENTORY_QUANTITY_INVALID",
        ),
        ProductInventoryQuantityBlocker::LimitExceeded => (
            "product.inventory_quantity_limit",
            "PRODUCT_INVENTORY_QUANTITY_LIMIT",
        ),
        ProductInventoryQuantityBlocker::IdentityUnavailable => (
            "product.inventory_quantity_identity_unavailable",
            "PRODUCT_INVENTORY_QUANTITY_IDENTITY_UNAVAILABLE",
        ),
        ProductInventoryQuantityBlocker::StateUnverified => (
            "product.inventory_quantity_state_unverified",
            "PRODUCT_INVENTORY_QUANTITY_STATE_UNVERIFIED",
        ),
        ProductInventoryQuantityBlocker::LocationUnavailable => (
            "product.inventory_quantity_location_unavailable",
            "PRODUCT_INVENTORY_QUANTITY_LOCATION_UNAVAILABLE",
        ),
        ProductInventoryQuantityBlocker::QuantityUnrepresentable => (
            "product.inventory_quantity_unrepresentable",
            "PRODUCT_INVENTORY_QUANTITY_UNREPRESENTABLE",
        ),
        ProductInventoryQuantityBlocker::InsufficientStock => (
            "product.inventory_quantity_insufficient",
            "PRODUCT_INVENTORY_QUANTITY_INSUFFICIENT",
        ),
        ProductInventoryQuantityBlocker::ConcurrentChange => (
            "product.inventory_quantity_changed",
            "PRODUCT_INVENTORY_QUANTITY_CHANGED",
        ),
        ProductInventoryQuantityBlocker::IsolationUnsupported => (
            "product.inventory_quantity_isolation_unsupported",
            "PRODUCT_INVENTORY_QUANTITY_ISOLATION_UNSUPPORTED",
        ),
        ProductInventoryQuantityBlocker::EventUnrepresentable => (
            "product.inventory_quantity_event_unrepresentable",
            "PRODUCT_INVENTORY_QUANTITY_EVENT_UNREPRESENTABLE",
        ),
        ProductInventoryQuantityBlocker::HistoryPresent => (
            "product.inventory_quantity_history_present",
            "PRODUCT_INVENTORY_QUANTITY_HISTORY_PRESENT",
        ),
        ProductInventoryQuantityBlocker::PublicationUnverified => (
            "product.inventory_quantity_publication_unverified",
            "PRODUCT_INVENTORY_QUANTITY_PUBLICATION_UNVERIFIED",
        ),
    };
    (blocker.kind(), code, public_code)
}

pub fn inventory_quantity_port_error(
    blocker: &crate::ProductInventoryQuantityBlocker,
) -> rustok_api::PortError {
    let (kind, code, _) = inventory_quantity_error_policy(blocker);
    rustok_api::PortError::new(kind, code, blocker.message(), false)
}

pub fn inventory_quantity_error_code(
    blocker: &crate::ProductInventoryQuantityBlocker,
) -> &'static str {
    inventory_quantity_error_policy(blocker).1
}

pub fn inventory_quantity_public_policy(
    blocker: &crate::ProductInventoryQuantityBlocker,
) -> (&'static str, &'static str, bool) {
    let (_, _, code) = inventory_quantity_error_policy(blocker);
    (blocker.message(), code, false)
}

/// Provider text and retry flags do not classify an owner refusal or certify its outcome.
pub fn inventory_quantity_public_failure(
    error: &rustok_api::PortError,
) -> Option<(&'static str, &'static str, bool)> {
    inventory_quantity_blocker(error)
        .as_ref()
        .map(inventory_quantity_public_policy)
}

pub fn inventory_quantity_blocker(
    error: &rustok_api::PortError,
) -> Option<crate::ProductInventoryQuantityBlocker> {
    crate::ProductInventoryQuantityBlocker::ALL
        .into_iter()
        .find(|blocker| {
            let (kind, code, _) = inventory_quantity_error_policy(blocker);
            error.kind == kind && error.code == code
        })
}
