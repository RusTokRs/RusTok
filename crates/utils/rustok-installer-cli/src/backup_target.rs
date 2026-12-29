//! Read-only backup target selector. No application database is opened and
//! the archive cannot supply the trusted key or executable composition.
use rustok_cli_core::{CliCoreResult, CommandOutcome};
use rustok_installer::{InstallComposition, InstallEventDelivery, load_base_distribution_receipt};

use crate::{environment, failed, input, option};
use rustok_installer_persistence::BackupTargetHistoryInput;
use std::path::Path;

/// Export exact, data-free evidence from the selected binary. Source
/// provenance and target signature are deliberately separate steps.
pub(super) fn observe_command(args: &serde_json::Value) -> CliCoreResult<CommandOutcome> {
    let options = args["options"]
        .as_object()
        .ok_or_else(|| input("backup composition observation requires normalized options"))?;
    if args
        .get("positionals")
        .is_some_and(|value| !value.as_array().is_some_and(Vec::is_empty))
        || options.len() != 1
        || !options.contains_key("event_delivery")
    {
        return Err(input(
            "backup composition observation requires only --event-delivery outbox or iggy",
        ));
    }
    let profile = option(&args["options"], "event_delivery").ok_or_else(|| {
        input("backup composition observation requires --event-delivery outbox or iggy")
    })?;
    let event_delivery = InstallEventDelivery::parse_cli_value(&profile)
        .map_err(|_| input("invalid backup composition event-delivery profile"))?;
    let actual = rustok_distribution::composition_identity();
    let observation = rustok_installer_persistence::observe_backup_composition(
        &InstallComposition {
            revision: actual.revision,
            hash: actual.hash,
        },
        &rustok_distribution::build_registry(),
        event_delivery,
    )
    .map_err(|error| input(error.to_string()))?;
    Ok(
        CommandOutcome::success("Linked backup composition observed; no restore authorized")
            .with_data(serde_json::to_value(observation).map_err(failed)?),
    )
}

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
                    | "history_candidate"
                    | "archive_sha256"
                    | "target_manifest_sha256"
                    | "acknowledge"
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
        .filter(|s| valid_sha256(s))
        .ok_or_else(|| input("backup target inspection requires --target-inventory-sha256 with a lowercase SHA-256"))?;
    let history_candidate = option(options, "history_candidate");
    let archive_sha = option(options, "archive_sha256");
    let manifest_sha = option(options, "target_manifest_sha256");
    let acknowledgement = option(options, "acknowledge");
    let registry = rustok_distribution::build_registry();
    let history = match (
        history_candidate.as_deref(),
        archive_sha.as_deref(),
        manifest_sha.as_deref(),
        acknowledgement.as_deref(),
    ) {
        (None, None, None, None) => None,
        (Some(path), Some(archive), Some(manifest), Some(ack))
            if [archive, manifest, ack].iter().all(|s| valid_sha256(s)) =>
        {
            Some(BackupTargetHistoryInput {
                candidate_path: Path::new(path),
                archive_sha256: archive,
                target_manifest_sha256: manifest,
                acknowledgement_sha256: ack,
            })
        }
        _ => {
            return Err(input(
                "backup history inspection requires --history-candidate, --archive-sha256, --target-manifest-sha256 and --acknowledge with exact lowercase SHA-256 identities",
            ));
        }
    };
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
        &registry,
        event_delivery,
        &inventory,
        chrono::Utc::now(),
        history,
    )
    .map_err(|error| input(error.to_string()))?;
    let message = if review.history.is_some() {
        "Signed target composition and selected migration history match; no restore authorized"
    } else {
        "Signed target inventory matches linked composition; no restore authorized"
    };
    Ok(CommandOutcome::success(message).with_data(serde_json::to_value(review).map_err(failed)?))
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
