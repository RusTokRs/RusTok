//! Read-only comparison of the independently signed target release with the
//! actual installer-linked migration inventory. This is not target database,
//! current operator, restore execution or serving admission.

use rustok_api::module_registry_contract::{
    MODULE_INVENTORY_PAGE_LIMIT, ModuleInventoryPage, is_valid_module_slug,
};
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
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

/// Optional exact archive-history review. The trusted caller supplies the
/// actual linked registry once, separately from these selected candidate facts.
pub struct BackupTargetHistoryInput<'a> {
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
    pub module_registry_sha256: String,
    pub schema_only_contributors: Vec<String>,
    pub event_delivery: InstallEventDelivery,
    pub signed_data_contract_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<RestoredHistoryReview>,
    pub execution_authorized: bool,
    pub restore_authorized: bool,
    pub serving_authorized: bool,
}

/// Data-free observation of the actual linked composition. The two JSON
/// strings are exact file contents (including the migration export's final
/// newline), not a live tenant registry response or authentication.
#[derive(Debug, Serialize)]
pub struct BackupCompositionObservation {
    pub composition_revision: String,
    pub composition_hash: String,
    pub event_delivery: InstallEventDelivery,
    pub target_inventory_sha256: String,
    pub migration_plan_json: String,
    pub module_registry_json: String,
    pub module_registry_sha256: String,
    pub schema_only_contributors: Vec<String>,
    pub execution_authorized: bool,
    pub restore_authorized: bool,
    pub serving_authorized: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BackupRegistryRow {
    module_slug: String,
    version: String,
    kind: &'static str,
}

/// One projection owner for the complete native roster used by both
/// observation and independently signed target history inspection.
fn linked_modules(registry: &ModuleRegistry) -> Vec<RestoredTargetModule> {
    registry
        .list()
        .into_iter()
        .map(|module| RestoredTargetModule {
            slug: module.slug().to_owned(),
            version: module.version().to_string(),
            always_on: registry.is_core(module.slug()),
        })
        .collect()
}

fn digest_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn observe_linked_composition(
    linked_composition: &InstallComposition,
    registry: &ModuleRegistry,
    event_delivery: InstallEventDelivery,
    inventory: &MigrationInventory,
) -> Result<BackupCompositionObservation, InstallExecutionError> {
    let invalid = || InstallExecutionError::new("invalid or incomplete linked backup composition");
    let modules = linked_modules(registry);
    if inventory.entries().is_empty()
        || inventory.entries().len() > 4096
        || modules.is_empty()
        || modules.len() > 256
        || modules.windows(2).any(|pair| pair[0].slug >= pair[1].slug)
        || modules.iter().any(|module| {
            !is_valid_module_slug(&module.slug)
                || module.version.is_empty()
                || module.version.len() > 128
                || !module.version.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'+' | b'-' | b'_')
                })
        })
    {
        return Err(invalid());
    }
    let contributors = inventory
        .entries()
        .iter()
        .filter_map(|entry| match &entry.owner {
            rustok_migrations::MigrationOwner::Module { slug } => Some(slug.clone()),
            rustok_migrations::MigrationOwner::Platform => None,
        })
        .collect();
    let registered = modules.iter().map(|module| module.slug.clone()).collect();
    let schema_only_contributors = rustok_migrations::execution::resolve_schema_only_contributors(
        &contributors,
        inventory.schema_only_contributors(),
        &registered,
    )
    .map_err(|error| InstallExecutionError::new(error.to_string()))?;
    let rows: Vec<_> = modules
        .into_iter()
        .map(|module| BackupRegistryRow {
            module_slug: module.slug,
            version: module.version,
            kind: if module.always_on { "core" } else { "optional" },
        })
        .collect();
    // The archive's existing registry page format carries a consistency
    // marker, not provenance. Domain-separate this offline observation from
    // tenant-scoped API snapshots; never invent a tenant or lifecycle state.
    let snapshot = format!(
        "sha256:{}",
        digest_bytes(
            &serde_json::to_vec(&(
                "linked-backup-composition-registry",
                &linked_composition.revision,
                &linked_composition.hash,
                &rows,
            ))
            .map_err(|_| invalid())?
        )
    );
    let pages: Vec<_> = rows
        .chunks(MODULE_INVENTORY_PAGE_LIMIT as usize)
        .map(|chunk| ModuleInventoryPage {
            rows: chunk.to_vec(),
            snapshot: snapshot.clone(),
            total_count: rows.len() as u32,
        })
        .collect();
    let module_registry_json = format!(
        "{}\n",
        serde_json::to_string_pretty(&pages).map_err(|_| invalid())?
    );
    let migration_plan_json =
        rustok_migrations::execution::restored_inventory_json(inventory).map_err(|_| invalid())?;
    const MAX_EVIDENCE_BYTES: usize = 16 * 1024 * 1024;
    if migration_plan_json.len() > MAX_EVIDENCE_BYTES
        || module_registry_json.len() > MAX_EVIDENCE_BYTES
    {
        return Err(invalid());
    }
    Ok(BackupCompositionObservation {
        composition_revision: linked_composition.revision.clone(),
        composition_hash: linked_composition.hash.clone(),
        event_delivery,
        target_inventory_sha256: digest_bytes(migration_plan_json.as_bytes()),
        module_registry_sha256: digest_bytes(module_registry_json.as_bytes()),
        module_registry_json,
        migration_plan_json,
        schema_only_contributors,
        execution_authorized: false,
        restore_authorized: false,
        serving_authorized: false,
    })
}

/// Observe and export the native registry and migration plan from the
/// selected linked distribution without opening any application database.
pub fn observe_backup_composition(
    linked_composition: &InstallComposition,
    registry: &ModuleRegistry,
    event_delivery: InstallEventDelivery,
) -> Result<BackupCompositionObservation, InstallExecutionError> {
    let inventory = linked_inventory(event_delivery)?;
    observe_linked_composition(linked_composition, registry, event_delivery, &inventory)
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
    registry: &ModuleRegistry,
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
    let linked_modules = linked_modules(registry);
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
    linked_registry: &ModuleRegistry,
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

    let observation = observe_linked_composition(
        linked_composition,
        linked_registry,
        event_delivery,
        &inventory,
    )?;
    let history = history
        .map(|input| inspect_history(input, linked_registry, &inventory))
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
        module_registry_sha256: observation.module_registry_sha256,
        schema_only_contributors: observation.schema_only_contributors,
        event_delivery,
        signed_data_contract_digest,
        history,
        execution_authorized: false,
        restore_authorized: false,
        serving_authorized: false,
    })
}
