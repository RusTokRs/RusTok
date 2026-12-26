//! Read-only backup target selector. No application database is opened and
//! the archive cannot supply the trusted key or executable composition.
use rustok_cli_core::{CliCoreResult, CommandOutcome};
use rustok_installer::{InstallComposition, InstallEventDelivery, load_base_distribution_receipt};

use crate::{environment, failed, input, option};

pub(super) fn inspect_command(args: &serde_json::Value) -> CliCoreResult<CommandOutcome> {
    let options = args["options"]
        .as_object()
        .ok_or_else(|| input("backup target inspection requires normalized options"))?;
    if args
        .get("positionals")
        .is_some_and(|value| !value.as_array().is_some_and(Vec::is_empty))
        || options.iter().any(|(name, value)| {
            !matches!(
                name.as_str(),
                "event_delivery"
                    | "target_inventory_sha256"
                    | "base_distribution_receipt"
                    | "base_distribution_public_key"
            ) || !value.as_str().is_some_and(|text| !text.trim().is_empty())
        })
    {
        return Err(input(
            "unsupported or invalid backup target inspection option",
        ));
    }
    let options = &args["options"];
    let profile = option(options, "event_delivery").ok_or_else(|| {
        input("backup target inspection requires --event-delivery outbox or iggy")
    })?;
    let event_delivery = InstallEventDelivery::parse_cli_value(&profile)
        .map_err(|_| input("invalid backup target event-delivery profile"))?;
    let inventory = option(options, "target_inventory_sha256")
        .filter(|s| s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .ok_or_else(|| input("backup target inspection requires --target-inventory-sha256 with a lowercase SHA-256"))?;
    let receipt_path = option(options, "base_distribution_receipt")
        .or_else(|| environment("RUSTOK_INSTALL_BASE_DISTRIBUTION_RECEIPT"))
        .ok_or_else(|| input("backup target inspection requires --base-distribution-receipt"))?;
    let key = option(options, "base_distribution_public_key")
        .or_else(|| environment("RUSTOK_INSTALL_BASE_DISTRIBUTION_PUBLIC_KEY"))
        .ok_or_else(|| input("backup target inspection requires --base-distribution-public-key"))?;
    let receipt = load_base_distribution_receipt(receipt_path, &key, chrono::Utc::now())
        .map_err(|_| input("signed backup target release could not be verified"))?;
    let actual = rustok_distribution::composition_identity();
    let review = rustok_installer_persistence::inspect_backup_target(
        receipt,
        &InstallComposition {
            revision: actual.revision,
            hash: actual.hash,
        },
        event_delivery,
        &inventory,
        chrono::Utc::now(),
    )
    .map_err(|error| input(error.to_string()))?;
    Ok(CommandOutcome::success(
        "Signed target inventory matches linked composition; no restore authorized",
    )
    .with_data(serde_json::to_value(review).map_err(failed)?))
}
