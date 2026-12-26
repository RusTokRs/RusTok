//! Read-only comparison of the independently signed target release with the
//! actual installer-linked migration inventory. This is not target database,
//! current operator, restore execution or serving admission.

use rustok_installer::{
    InstallComposition, InstallEventDelivery, InstallExecutionError,
    VerifiedInstallBaseDistributionReceipt,
};
use serde::Serialize;

/// Diagnostic projection, deliberately not an authorization token.
#[derive(Debug, Serialize)]
pub struct BackupTargetReview {
    pub composition_revision: String,
    pub composition_hash: String,
    pub preparation_id: uuid::Uuid,
    pub distribution_release_id: uuid::Uuid,
    pub bundle_root_digest: String,
    pub signed_receipt_digest: String,
    pub target_inventory_sha256: String,
    pub event_delivery: InstallEventDelivery,
    pub signed_data_contract_digest: String,
    pub execution_authorized: bool,
    pub serving_authorized: bool,
}

/// Shared digest convention with the migration owner's export-migration-plan
/// and restored-phase request (canonical pretty JSON including final newline).
pub fn backup_target_inventory_sha256(
    event_delivery: InstallEventDelivery,
) -> Result<String, InstallExecutionError> {
    let inventory = crate::seaorm_ports::installation_schema_for_profile(event_delivery)
        .inventory()
        .map_err(|_| {
            InstallExecutionError::new("requested target migration inventory is unavailable")
        })?;
    rustok_migrations::execution::restored_inventory_sha256(&inventory).map_err(|_| {
        InstallExecutionError::new("could not digest linked target migration inventory")
    })
}

/// The caller must obtain the host composition from the trusted linked
/// distribution and verify the receipt with the existing owner loader and
/// separately configured public key. Never accept an archive-provided key.
/// This refuses the opaque/placeholder migration digest used in earlier
/// fixtures; a recovery signer must bind the canonical export digest exactly.
pub fn inspect_backup_target(
    receipt: VerifiedInstallBaseDistributionReceipt,
    linked_composition: &InstallComposition,
    event_delivery: InstallEventDelivery,
    reviewed_inventory_sha256: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<BackupTargetReview, InstallExecutionError> {
    let payload = receipt.payload();
    if now < payload.issued_at || now >= payload.expires_at {
        return Err(InstallExecutionError::new(
            "signed target release is outside its validity interval",
        ));
    }
    if payload.host_composition_revision != linked_composition.revision
        || payload.host_composition_hash != linked_composition.hash
    {
        return Err(InstallExecutionError::new(
            "signed target release differs from linked composition",
        ));
    }
    let actual = backup_target_inventory_sha256(event_delivery)?;
    if actual != reviewed_inventory_sha256 {
        return Err(InstallExecutionError::new(
            "reviewed target inventory differs from linked migration inventory",
        ));
    }
    if payload.migration_plan_digest != format!("sha256:{actual}") {
        return Err(InstallExecutionError::new(
            "signed target release does not bind the linked canonical migration inventory",
        ));
    }

    let signed_data_contract_digest = payload.data_contract_digest.clone();
    let binding = receipt
        .into_binding()
        .map_err(|_| InstallExecutionError::new("signed target release binding is invalid"))?;
    let signed_receipt_digest = binding
        .bootstrap_receipt
        .as_ref()
        .ok_or_else(|| InstallExecutionError::new("signed target release receipt is missing"))?
        .digest()
        .map_err(|_| InstallExecutionError::new("could not digest signed target receipt"))?;

    Ok(BackupTargetReview {
        composition_revision: linked_composition.revision.clone(),
        composition_hash: linked_composition.hash.clone(),
        preparation_id: binding.preparation_id,
        distribution_release_id: binding.distribution_release_id,
        bundle_root_digest: binding.bundle_root_digest,
        signed_receipt_digest,
        target_inventory_sha256: actual,
        event_delivery,
        signed_data_contract_digest,
        execution_authorized: false,
        serving_authorized: false,
    })
}
