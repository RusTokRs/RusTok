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
    let args: Vec<&str> = args.iter()
        .map(|arg| arg.to_str().ok_or("Arguments must be valid UTF-8."))
        .collect::<Result<_, _>>()?;
    enum Command<'a> {
        Adopt { route: &'a str, operator: &'a str, digest: String },
        Status,
        ShowDrain,
        ObserveDrain { route: &'a str, generation: i64, config: &'a str, operator: Option<&'a str> },
        CheckReceipts { route: &'a str, generation: i64, include_outbox: bool },
        Change { route: &'a str, operator: &'a str, generation: i64, open: bool },
    }
    let command = match args.as_slice() {
        ["adopt", route, evidence_file, operator, "--attest-offline-history"] =>
            Command::Adopt { route, operator, digest: evidence_digest(evidence_file)? },
        ["status"] => Command::Status,
        ["show-drain"] => Command::ShowDrain,
        ["record-drain", route, generation, config, operator, "--attest-offline"] =>
            Command::ObserveDrain { route, generation: paused_generation(generation)?, config, operator: Some(operator) },
        ["revalidate-drain", route, generation, config, "--attest-offline"] =>
            Command::ObserveDrain { route, generation: paused_generation(generation)?, config, operator: None },
        ["check-receipts", route, generation, profile @ ("outbox" | "iggy")] => {
            let generation = paused_generation(generation)?;
            Command::CheckReceipts { route, generation, include_outbox: *profile == "outbox" }
        }
        [action @ ("pause" | "resume"), route, generation, operator] => {
            let generation = generation.parse::<i64>().ok().filter(|n| *n >= 0)
                .ok_or("Expected generation must be a nonnegative integer.")?;
            Command::Change { route, operator, generation, open: *action == "resume" }
        }
        _ => return Err(USAGE.into()),
    };
    let url = env::var(DATABASE_URL_ENV)
        .map_err(|_| format!("Set {DATABASE_URL_ENV} to the writer PostgreSQL URL."))?;
    if !url.starts_with("postgres://") && !url.starts_with("postgresql://") {
        return Err(format!("{DATABASE_URL_ENV} must be a PostgreSQL URL."));
    }
    let mut options = ConnectOptions::new(url);
    options.max_connections(1)
        .connect_timeout(Duration::from_secs(15))
        .acquire_timeout(Duration::from_secs(15))
        .sqlx_logging(false);
    let db = Database::connect(options).await
        .map_err(|_| format!("Could not connect to PostgreSQL using {DATABASE_URL_ENV}."))?;
    let store = SocialGraphIndexDlqReceiptStore::new(db.clone());
    let group = SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
    let result = match command {
        Command::Adopt { route, operator, digest } => store
            .adopt_legacy_physical_route(group, route, operator, &digest).await
            .map(|()| "Legacy route adoption recorded (or identical adoption already present).".into()),
        Command::Status => store.physical_route_admission(group).await.map(|status| match status {
            None => "Physical route is not bound.".into(),
            Some(status) => format!("Route {}, generation {}, admission {}.",
                status.route_fingerprint, status.generation, if status.is_open() { "open" } else { "paused" }),
        }),
        Command::ShowDrain => store.current_drain_observation(group).await
            .map(|evidence| evidence.map_or_else(
                || "No observation for the current paused generation.".into(),
                |value| format!("Historical observation (not live authorization): {value}"),
            )),
        Command::ObserveDrain { route, generation, config, operator } => {
            // Refuse stale generation before connecting to any broker.
            let status = store.physical_route_admission(group).await
                .map_err(|error| format!("Physical route operation refused [{}].", error.stable_code()))?
                .ok_or("Physical route is not bound.")?;
            if status.route_fingerprint != route || status.generation != generation || status.is_open() {
                return Err("Current paused route/generation does not match.".into());
            }
            let config = read_iggy_config(config)?;
            let observer = OfflineContractDrainObserver::connect(&db, config, route).await
                .map_err(|_| "Could not admit the existing broker and persisted Events profile.".to_owned())?;
            let result = match operator {
                Some(operator) => store.record_coordinated_drain_observation(&observer, route, generation, operator).await,
                None => store.revalidate_coordinated_drain_observation(&observer, route, generation).await,
            };
            let close = observer.shutdown().await;
            if close.is_err() {
                return Err("Could not close offline observer; verify stored observation before retrying.".into());
            }
            result.map(|()| if operator.is_some() {
                "Drain observation recorded for the paused generation. No transition authorized.".into()
            } else {
                "Live drain observation matches stored evidence. Continued quiescence and commit-time revalidation still required.".into()
            })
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
    result.map_err(|error| format!("Physical route operation refused [{}].", error.stable_code()))
}

fn paused_generation(value: &str) -> Result<i64, String> {
    value.parse::<i64>().ok().filter(|n| *n > 0 && *n % 2 == 1)
        .ok_or_else(|| "Paused generation must be a positive odd integer.".into())
}

fn read_iggy_config(path: &str) -> Result<OfflineIggyConfig, String> {
    let file = File::open(path).map_err(|_| "Cannot open Iggy configuration.".to_owned())?;
    let metadata = file.metadata().map_err(|_| "Cannot inspect Iggy configuration.".to_owned())?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return Err("Iggy configuration must be a regular file of at most 1 MiB.".into());
    }
    serde_json::from_reader(file.take(1024 * 1024 + 1))
        .map_err(|_| "Invalid Iggy configuration JSON.".into())
}

fn evidence_digest(path: &str) -> Result<String, String> {
    let mut file = File::open(path).map_err(|_| "Cannot open reviewed evidence file.".to_owned())?;
    if !file.metadata().map_err(|_| "Cannot inspect reviewed evidence file.".to_owned())?.is_file() {
        return Err("Reviewed evidence must be a regular file.".into());
    }
    digest_reader(&mut file)
}

fn digest_reader(reader: &mut impl Read) -> Result<String, String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 8192];
    let mut nonempty = false;
    loop {
        let read = reader.read(&mut buffer).map_err(|_| "Cannot read reviewed evidence file.".to_owned())?;
        if read == 0 { break; }
        nonempty = true;
        hasher.update(&buffer[..read]);
    }
    if !nonempty {
        return Err("Reviewed evidence file must not be empty.".into());
    }
    Ok(format!("{:x}", hasher.finalize()))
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
            assert_eq!(run(&args).await.unwrap_err(), "Expected generation must be a nonnegative integer.");
        }
    }

    #[tokio::test]
    async fn receipt_drain_requires_a_paused_generation_before_database_access() {
        for generation in ["0", "2", "-1", "invalid"] {
            let args = ["check-receipts", "unused", generation, "outbox"].map(std::ffi::OsString::from);
            assert_eq!(run(&args).await.unwrap_err(), "Paused generation must be a positive odd integer.");
        }
    }

    #[tokio::test]
    async fn coordinated_drain_requires_offline_attestation_and_odd_generation() {
        let missing = ["record-drain", "unused", "1", "unused", "unused"].map(std::ffi::OsString::from);
        assert_eq!(run(&missing).await.unwrap_err(), USAGE);
        let even = ["revalidate-drain", "unused", "2", "unused", "--attest-offline"].map(std::ffi::OsString::from);
        assert_eq!(run(&even).await.unwrap_err(), "Paused generation must be a positive odd integer.");
    }

    #[tokio::test]
    async fn command_requires_explicit_attestation_before_reading_evidence() {
        let args = ["adopt", "unused", "unused", "unused"].map(std::ffi::OsString::from);
        assert_eq!(run(&args).await.unwrap_err(), USAGE);
    }
}
