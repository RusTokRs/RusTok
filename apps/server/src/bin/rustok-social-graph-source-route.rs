#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::{env, fs::File, io::Read, process::ExitCode, time::Duration};

use rustok_events_module::{OfflineContractDrainObserver, OfflineIggyConfig};
use rustok_social_graph::index_consumer::SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
use rustok_social_graph::index_dlq_receipt::SocialGraphIndexDlqReceiptStore;
use sea_orm::{ConnectOptions, Database};
use sha2::{Digest, Sha256};

const DATABASE_URL_ENV: &str = "RUSTOK_SOCIAL_GRAPH_ROUTE_DATABASE_URL";
const USAGE: &str = "Usage: rustok-social-graph-source-route adopt <historical-route-fingerprint> <evidence-file> <operator-id> --attest-offline-history\n\
    Or: rustok-social-graph-source-route status\n\
    Or: rustok-social-graph-source-route <pause|resume> <bound-route-fingerprint> <expected-generation> <operator-id>\n\
    Or: rustok-social-graph-source-route check-receipts <bound-route-fingerprint> <paused-generation> <outbox|iggy>\n\
    Or: rustok-social-graph-source-route record-drain <bound-route> <paused-generation> <iggy-config.json> <operator-id> --attest-offline\n\
    Or: rustok-social-graph-source-route revalidate-drain <bound-route> <paused-generation> <iggy-config.json> --attest-offline\n\
    Or: rustok-social-graph-source-route show-drain\n\
    Or: rustok-social-graph-source-route select-successor <bound-route> <paused-generation> <old-iggy-config.json> <target-route> <operator-id> --attest-offline\n\
    Or: rustok-social-graph-source-route show-successor\n\
    Or: rustok-social-graph-source-route admit-target <bound-route> <paused-generation> <old-iggy-config.json> <target-iggy-config.json> <operator-id> --attest-offline\n\
    Or: rustok-social-graph-source-route show-target\n\
    Adoption requires independent history evidence and stopped writers. Pause is not drain proof.\n\
    Set RUSTOK_SOCIAL_GRAPH_ROUTE_DATABASE_URL to the writer PostgreSQL URL.";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if matches!(args.as_slice(), [flag] if flag == "--help" || flag == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match run(&args).await {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: &[std::ffi::OsString]) -> Result<String, String> {
    let args: Vec<&str> = args
        .iter()
        .map(|arg| arg.to_str().ok_or("Arguments must be valid UTF-8."))
        .collect::<Result<_, _>>()?;
    enum DrainAction<'a> {
        Record(&'a str),
        Revalidate,
        SelectSuccessor {
            target_route: &'a str,
            operator: &'a str,
        },
        AdmitTarget {
            target_config: &'a str,
            operator: &'a str,
        },
    }
    enum Command<'a> {
        Adopt {
            route: &'a str,
            operator: &'a str,
            digest: String,
        },
        Status,
        ShowDrain,
        ShowSuccessor,
        ShowTarget,
        ObserveDrain {
            route: &'a str,
            generation: i64,
            config: &'a str,
            action: DrainAction<'a>,
        },
        CheckReceipts {
            route: &'a str,
            generation: i64,
            include_outbox: bool,
        },
        Change {
            route: &'a str,
            operator: &'a str,
            generation: i64,
            open: bool,
        },
    }
    let command = match args.as_slice() {
        [
            "adopt",
            route,
            evidence_file,
            operator,
            "--attest-offline-history",
        ] => Command::Adopt {
            route,
            operator,
            digest: evidence_digest(evidence_file)?,
        },
        ["status"] => Command::Status,
        ["show-drain"] => Command::ShowDrain,
        ["show-successor"] => Command::ShowSuccessor,
        ["show-target"] => Command::ShowTarget,
        [
            "admit-target",
            route,
            generation,
            config,
            target_config,
            operator,
            "--attest-offline",
        ] => Command::ObserveDrain {
            route,
            generation: paused_generation(generation)?,
            config,
            action: DrainAction::AdmitTarget {
                target_config,
                operator,
            },
        },
        [
            "record-drain",
            route,
            generation,
            config,
            operator,
            "--attest-offline",
        ] => Command::ObserveDrain {
            route,
            generation: paused_generation(generation)?,
            config,
            action: DrainAction::Record(operator),
        },
        [
            "revalidate-drain",
            route,
            generation,
            config,
            "--attest-offline",
        ] => Command::ObserveDrain {
            route,
            generation: paused_generation(generation)?,
            config,
            action: DrainAction::Revalidate,
        },
        [
            "select-successor",
            route,
            generation,
            config,
            target_route,
            operator,
            "--attest-offline",
        ] => {
            let generation = paused_generation(generation)?;
            if target_route == route
                || target_route.len() != 64
                || !target_route
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(
                    "Target route must be a different lowercase SHA-256 fingerprint.".into(),
                );
            }
            Command::ObserveDrain {
                route,
                generation,
                config,
                action: DrainAction::SelectSuccessor {
                    target_route,
                    operator,
                },
            }
        }
        [
            "check-receipts",
            route,
            generation,
            profile @ ("outbox" | "iggy"),
        ] => {
            let generation = paused_generation(generation)?;
            Command::CheckReceipts {
                route,
                generation,
                include_outbox: *profile == "outbox",
            }
        }
        [action @ ("pause" | "resume"), route, generation, operator] => {
            let generation = generation
                .parse::<i64>()
                .ok()
                .filter(|n| *n >= 0)
                .ok_or("Expected generation must be a nonnegative integer.")?;
            Command::Change {
                route,
                operator,
                generation,
                open: *action == "resume",
            }
        }
        _ => return Err(USAGE.into()),
    };
    let url = env::var(DATABASE_URL_ENV)
        .map_err(|_| format!("Set {DATABASE_URL_ENV} to the writer PostgreSQL URL."))?;
    if !url.starts_with("postgres://") && !url.starts_with("postgresql://") {
        return Err(format!("{DATABASE_URL_ENV} must be a PostgreSQL URL."));
    }
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .connect_timeout(Duration::from_secs(15))
        .acquire_timeout(Duration::from_secs(15))
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .map_err(|_| format!("Could not connect to PostgreSQL using {DATABASE_URL_ENV}."))?;
    let store = SocialGraphIndexDlqReceiptStore::new(
        db.clone(),
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
    );
    let group = SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
    let result = match command {
        Command::Adopt { route, operator, digest } => store
            .adopt_legacy_physical_route(group, route, operator, &digest).await
            .map(|()| "Legacy route adoption recorded (or identical adoption already present).".into()),
        Command::Status => {
            let selected = store.selected_physical_group().await
                .map_err(|error| format!("Physical namespace selection lookup refused [{}].", error.stable_code()))?;
            store.physical_route_admission(&selected).await.map(|status| match status {
                None => format!("Selected group {selected}; physical route is not bound."),
                Some(status) if selected != group => format!(
                    "Selected successor {selected}, route {}, generation {}. Predecessor {group} is retired. Source release required; intake prohibited.",
                    status.route_fingerprint, status.generation,
                ),
                Some(status) => format!("Group {selected}, route {}, generation {}, admission {}.",
                    status.route_fingerprint, status.generation, if status.is_open() { "open" } else { "paused" }),
            })
        },
        Command::ShowDrain => store.current_drain_observation(group).await
            .map(|evidence| evidence.map_or_else(
                || "No observation for the current paused generation.".into(),
                |value| format!("Historical observation (not live authorization): {value}"),
            )),
        Command::ShowSuccessor => store.current_successor_selection(group).await.map(|selection| {
            selection.map_or_else(
                || "No successor reserved for the current paused generation.".into(),
                |s| format!("Reserved group {} for target route {}, predecessor {} generation {}, operator {}. Not activated.",
                    s.successor_group, s.target_route, s.predecessor_group, s.predecessor_generation, s.operator_id),
            )
        }),
        Command::ShowTarget => store.current_successor_target_admission(group).await.map(|boundary| {
            boundary.map_or_else(
                || "No target admission for the current paused generation.".into(),
                |value| format!("Historical pristine target observation (not activation authority): {value}"),
            )
        }),
        Command::ObserveDrain { route, generation, config, action } => {
            // Refuse stale generation before connecting to any broker.
            let status = store.physical_route_admission(group).await
                .map_err(|error| format!("Physical route operation refused [{}].", error.stable_code()))?
                .ok_or("Physical route is not bound.")?;
            if status.route_fingerprint != route || status.generation != generation || status.is_open() {
                return Err("Current paused route/generation does not match.".into());
            }
            // Resolve target intent from the durable reservation, never
            // from an independently supplied command-line fingerprint.
            let target_spec = if let DrainAction::AdmitTarget { target_config, .. } = &action {
                let selection = store.current_successor_selection(group).await
                    .map_err(|error| format!("Successor selection lookup refused [{}].", error.stable_code()))?
                    .ok_or("No reservation for the current paused generation.")?;
                if selection.predecessor_generation != generation || selection.target_route == route {
                    return Err("Current successor reservation does not match.".into());
                }
                Some((read_iggy_config(target_config)?, selection.target_route))
            } else {
                None
            };
            let config = read_iggy_config(config)?;
            let observer = OfflineContractDrainObserver::connect(&db, config, route, std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction)).await
                .map_err(|_| "Could not admit the existing broker and persisted Events profile.".to_owned())?;
            // Close the predecessor observer even if target admission fails.
            let target_observer = match target_spec {
                Some((config, target_route)) => match OfflineContractDrainObserver::connect(&db, config, &target_route, std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction)).await {
                    Ok(target) => Some(target),
                    Err(_) => {
                        observer.shutdown().await.map_err(|_| "Could not close predecessor observer.")?;
                        return Err("Could not observe the existing reserved target broker.".into());
                    }
                },
                None => None,
            };
            let result = match action {
                DrainAction::Record(operator) => store.record_coordinated_drain_observation(&observer, route, generation, operator).await
                    .map(|()| "Drain observation recorded for the paused generation. No transition authorized.".into()),
                DrainAction::Revalidate => store.revalidate_coordinated_drain_observation(&observer, route, generation).await
                    .map(|()| "Live drain observation matches stored evidence. Continued quiescence and commit-time revalidation still required.".into()),
                DrainAction::SelectSuccessor { target_route, operator } => store.select_physical_successor(
                    &observer, route, generation, target_route, operator,
                ).await.map(|s| format!("Reserved successor {} for target route {} at predecessor generation {}. Not activated; target readiness is not established.",
                    s.successor_group, s.target_route, s.predecessor_generation)),
                DrainAction::AdmitTarget { operator, .. } => match target_observer.as_ref() {
                    Some(target) => store.admit_successor_target(&observer, target, route, generation, operator).await
                        .map(|s| format!("Recorded pristine target boundary for {} on route {}. Successor is not activated.",
                            s.successor_group, s.target_route)),
                    None => Err(rustok_social_graph::index_dlq_receipt::SocialGraphIndexDlqReceiptError::TargetAdmissionConflict),
                },
            };
            let target_close = match target_observer {
                Some(target) => target.shutdown().await,
                None => Ok(()),
            };
            let close = observer.shutdown().await;
            if close.is_err() || target_close.is_err() {
                return Err("Could not close offline observer; verify stored observation before retrying.".into());
            }
            result
        }
        Command::CheckReceipts { route, generation, include_outbox } => store
            .verify_paused_receipt_drain(group, route, generation, include_outbox).await
            .map(|()| if include_outbox {
                "SQL poison receipts and deployment-wide Outbox drain checked. Broker drain and quiescence are NOT established.".into()
            } else {
                "SQL poison receipts checked only. Journal, broker drain and quiescence are NOT established.".into()
            }),
        Command::Change { route, operator, generation, open } => store
            .change_physical_route_admission(group, route, generation, open, operator).await
            .map(|next| format!("Admission {} at generation {next}. This does not prove drain.",
                if open { "open" } else { "paused" })),
    };
    result.map_err(|error| {
        format!(
            "Physical route operation refused [{}].",
            error.stable_code()
        )
    })
}

fn paused_generation(value: &str) -> Result<i64, String> {
    value
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0 && *n % 2 == 1)
        .ok_or_else(|| "Paused generation must be a positive odd integer.".into())
}

fn read_iggy_config(path: &str) -> Result<OfflineIggyConfig, String> {
    let file = File::open(path).map_err(|_| "Cannot open Iggy configuration.".to_owned())?;
    let metadata = file
        .metadata()
        .map_err(|_| "Cannot inspect Iggy configuration.".to_owned())?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return Err("Iggy configuration must be a regular file of at most 1 MiB.".into());
    }
    serde_json::from_reader(file.take(1024 * 1024 + 1))
        .map_err(|_| "Invalid Iggy configuration JSON.".into())
}

fn evidence_digest(path: &str) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|_| "Cannot open reviewed evidence file.".to_owned())?;
    if !file
        .metadata()
        .map_err(|_| "Cannot inspect reviewed evidence file.".to_owned())?
        .is_file()
    {
        return Err("Reviewed evidence must be a regular file.".into());
    }
    digest_reader(&mut file)
}

fn digest_reader(reader: &mut impl Read) -> Result<String, String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 8192];
    let mut nonempty = false;
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|_| "Cannot read reviewed evidence file.".to_owned())?;
        if read == 0 {
            break;
        }
        nonempty = true;
        hasher.update(&buffer[..read]);
    }
    if !nonempty {
        return Err("Reviewed evidence file must not be empty.".into());
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_digest_requires_nonempty_exact_bytes() {
        assert!(digest_reader(&mut &b""[..]).is_err());
        assert_eq!(
            digest_reader(&mut &b"abc"[..]).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_ne!(
            digest_reader(&mut &b"abc"[..]).unwrap(),
            digest_reader(&mut &b"abc\n"[..]).unwrap()
        );
    }

    #[tokio::test]
    async fn change_command_rejects_invalid_generation_before_database_access() {
        for generation in ["-1", "9223372036854775808", "invalid"] {
            let args = ["pause", "unused", generation, "unused"].map(std::ffi::OsString::from);
            assert_eq!(
                run(&args).await.unwrap_err(),
                "Expected generation must be a nonnegative integer."
            );
        }
    }

    #[tokio::test]
    async fn receipt_drain_requires_a_paused_generation_before_database_access() {
        for generation in ["0", "2", "-1", "invalid"] {
            let args =
                ["check-receipts", "unused", generation, "outbox"].map(std::ffi::OsString::from);
            assert_eq!(
                run(&args).await.unwrap_err(),
                "Paused generation must be a positive odd integer."
            );
        }
    }

    #[tokio::test]
    async fn coordinated_drain_requires_offline_attestation_and_odd_generation() {
        let missing =
            ["record-drain", "unused", "1", "unused", "unused"].map(std::ffi::OsString::from);
        assert_eq!(run(&missing).await.unwrap_err(), USAGE);
        let even = [
            "revalidate-drain",
            "unused",
            "2",
            "unused",
            "--attest-offline",
        ]
        .map(std::ffi::OsString::from);
        assert_eq!(
            run(&even).await.unwrap_err(),
            "Paused generation must be a positive odd integer."
        );
    }

    #[tokio::test]
    async fn target_admission_requires_attestation_and_paused_generation_before_io() {
        let missing =
            ["admit-target", "unused", "1", "old", "new", "operator"].map(std::ffi::OsString::from);
        assert_eq!(run(&missing).await.unwrap_err(), USAGE);
        for invalid in ["0", "2", "-1", "invalid"] {
            let args = [
                "admit-target",
                "unused",
                invalid,
                "old",
                "new",
                "operator",
                "--attest-offline",
            ]
            .map(std::ffi::OsString::from);
            assert_eq!(
                run(&args).await.unwrap_err(),
                "Paused generation must be a positive odd integer."
            );
        }
    }

    #[tokio::test]
    async fn successor_command_rejects_invalid_intent_before_network_access() {
        let route = "a".repeat(64);
        let target = "b".repeat(64);
        let missing = [
            "select-successor",
            route.as_str(),
            "1",
            "unused",
            target.as_str(),
            "operator",
        ]
        .map(std::ffi::OsString::from);
        assert_eq!(run(&missing).await.unwrap_err(), USAGE);
        for invalid in [route.as_str(), "not-a-fingerprint"] {
            let args = [
                "select-successor",
                route.as_str(),
                "1",
                "unused",
                invalid,
                "operator",
                "--attest-offline",
            ]
            .map(std::ffi::OsString::from);
            assert_eq!(
                run(&args).await.unwrap_err(),
                "Target route must be a different lowercase SHA-256 fingerprint."
            );
        }
        let even = [
            "select-successor",
            route.as_str(),
            "2",
            "unused",
            target.as_str(),
            "operator",
            "--attest-offline",
        ]
        .map(std::ffi::OsString::from);
        assert_eq!(
            run(&even).await.unwrap_err(),
            "Paused generation must be a positive odd integer."
        );
    }

    #[tokio::test]
    async fn command_requires_explicit_attestation_before_reading_evidence() {
        let args = ["adopt", "unused", "unused", "unused"].map(std::ffi::OsString::from);
        assert_eq!(run(&args).await.unwrap_err(), USAGE);
    }
}
