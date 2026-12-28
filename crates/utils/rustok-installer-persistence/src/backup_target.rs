//! Read-only comparison of the independently signed target release with the
//! actual installer-linked migration inventory. This is not target database,
//! current operator, restore execution or serving admission.

use rustok_core::ModuleRegistry;
use rustok_installer::{
    InstallComposition, InstallEventDelivery, InstallExecutionError,
    VerifiedInstallBaseDistributionReceipt,
};
use rustok_migrations::{
    MigrationInventory,
    execution::{
        ExecutionError, RestoredHistoryCandidate, RestoredHistoryReview, RestoredTargetModule,
        review_restored_history_candidate,
    },
};
use serde::Serialize;
use std::{fs, path::Path};

/// Optional exact archive-history review. The registry must be observed by
/// the trusted host that supplied the linked composition identity.
pub struct BackupTargetHistoryInput<'a> {
    pub linked_registry: &'a ModuleRegistry,
    pub candidate_path: &'a Path,
    pub archive_sha256: &'a str,
    pub target_manifest_sha256: &'a str,
    pub acknowledgement_sha256: &'a str,
}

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<RestoredHistoryReview>,
    pub execution_authorized: bool,
    pub restore_authorized: bool,
    pub serving_authorized: bool,
}

/// Shared digest convention with the migration owner's export-migration-plan
/// and restored-phase request (canonical pretty JSON including final newline).
pub fn backup_target_inventory_sha256(
    event_delivery: InstallEventDelivery,
) -> Result<String, InstallExecutionError> {
    let inventory = linked_inventory(event_delivery)?;
    digest_inventory(&inventory)
}

fn digest_inventory(inventory: &MigrationInventory) -> Result<String, InstallExecutionError> {
    rustok_migrations::execution::restored_inventory_sha256(inventory).map_err(|_| {
        InstallExecutionError::new("could not digest linked target migration inventory")
    })
}

fn linked_inventory(
    event_delivery: InstallEventDelivery,
) -> Result<MigrationInventory, InstallExecutionError> {
    crate::seaorm_ports::installation_schema_for_profile(event_delivery)
        .inventory()
        .map_err(|_| {
            InstallExecutionError::new("requested target migration inventory is unavailable")
        })
}

fn inspect_history(
    input: BackupTargetHistoryInput<'_>,
    inventory: &MigrationInventory,
) -> Result<RestoredHistoryReview, InstallExecutionError> {
    // Local evidence must be in a trusted operator-controlled directory; the
    // bounded decoder never follows a path supplied by the candidate itself.
    let invalid_file = || InstallExecutionError::new("invalid backup history candidate file");
    if !fs::symlink_metadata(input.candidate_path)
        .map_err(|_| invalid_file())?
        .is_file()
    {
        return Err(invalid_file());
    }
    let file = fs::File::open(input.candidate_path).map_err(|_| invalid_file())?;
    let candidate = RestoredHistoryCandidate::read(file).map_err(|_| invalid_file())?;
    let linked_modules: Vec<_> = input
        .linked_registry
        .list()
        .into_iter()
        .map(|module| RestoredTargetModule {
            slug: module.slug().to_owned(),
            version: module.version().to_string(),
            always_on: input.linked_registry.is_core(module.slug()),
        })
        .collect();
    if candidate.request.target_modules != linked_modules {
        return Err(InstallExecutionError::new(
            "reviewed target membership differs from signed linked registry",
        ));
    }
    review_restored_history_candidate(
        inventory,
        &candidate,
        input.archive_sha256,
        input.target_manifest_sha256,
        input.acknowledgement_sha256,
    )
    .map_err(|error| match error {
        ExecutionError::InvalidRestoredHistory(reason) => InstallExecutionError::new(reason),
        error @ ExecutionError::UnregisteredTargetContributors(_) => {
            InstallExecutionError::new(error.to_string())
        }
        _ => InstallExecutionError::new(
            "backup history differs from the selected archive, target or canonical migration plan",
        ),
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
    history: Option<BackupTargetHistoryInput<'_>>,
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
    let inventory = linked_inventory(event_delivery)?;
    let actual = digest_inventory(&inventory)?;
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

    let history = history
        .map(|input| inspect_history(input, &inventory))
        .transpose()?;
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
        history,
        execution_authorized: false,
        restore_authorized: false,
        serving_authorized: false,
    })
}
