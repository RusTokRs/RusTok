#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::{env, fs::File, io::Read, process::ExitCode, time::Duration};

use rustok_social_graph::index_consumer::SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
use rustok_social_graph::index_dlq_receipt::SocialGraphIndexDlqReceiptStore;
use sea_orm::{ConnectOptions, Database};
use sha2::{Digest, Sha256};

const DATABASE_URL_ENV: &str = "RUSTOK_SOCIAL_GRAPH_ROUTE_DATABASE_URL";
const USAGE: &str = "Usage: rustok-social-graph-source-route adopt <historical-route-fingerprint> <evidence-file> <operator-id> --attest-offline-history\n\
    Or: rustok-social-graph-source-route status\n\
    Or: rustok-social-graph-source-route <pause|resume> <bound-route-fingerprint> <expected-generation> <operator-id>\n\
    Or: rustok-social-graph-source-route check-receipts <bound-route-fingerprint> <paused-generation> <outbox|iggy>\n\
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
        CheckReceipts { route: &'a str, generation: i64, include_outbox: bool },
        Change { route: &'a str, operator: &'a str, generation: i64, open: bool },
    }
    let command = match args.as_slice() {
        ["adopt", route, evidence_file, operator, "--attest-offline-history"] =>
            Command::Adopt { route, operator, digest: evidence_digest(evidence_file)? },
        ["status"] => Command::Status,
        ["check-receipts", route, generation, profile @ ("outbox" | "iggy")] => {
            let generation = generation.parse::<i64>().ok().filter(|n| *n > 0 && *n % 2 == 1)
                .ok_or("Paused generation must be a positive odd integer.")?;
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
    let store = SocialGraphIndexDlqReceiptStore::new(db);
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
    async fn command_requires_explicit_attestation_before_reading_evidence() {
        let args = ["adopt", "unused", "unused", "unused"].map(std::ffi::OsString::from);
        assert_eq!(run(&args).await.unwrap_err(), USAGE);
    }
}
