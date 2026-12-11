#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::{env, fs::File, io::Read, process::ExitCode, time::Duration};

use rustok_social_graph::index_consumer::SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
use rustok_social_graph::index_dlq_receipt::SocialGraphIndexDlqReceiptStore;
use sea_orm::{ConnectOptions, Database};
use sha2::{Digest, Sha256};

const DATABASE_URL_ENV: &str = "RUSTOK_SOCIAL_GRAPH_ROUTE_DATABASE_URL";
const USAGE: &str = "Usage: rustok-social-graph-source-route adopt <historical-route-fingerprint> <evidence-file> <operator-id> --attest-offline-history\n\
    Stop every receipt writer and review independent evidence of historical route provenance first.\n\
    Set RUSTOK_SOCIAL_GRAPH_ROUTE_DATABASE_URL to the writer PostgreSQL URL.";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if matches!(args.as_slice(), [flag] if flag == "--help" || flag == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match run(&args).await {
        Ok(()) => {
            println!("Legacy route adoption recorded (or identical adoption already present).");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: &[std::ffi::OsString]) -> Result<(), String> {
    let args: Vec<&str> = args.iter()
        .map(|arg| arg.to_str().ok_or("Arguments must be valid UTF-8."))
        .collect::<Result<_, _>>()?;
    let ["adopt", route, evidence_file, operator, "--attest-offline-history"] = args.as_slice() else {
        return Err(USAGE.into());
    };
    let evidence_sha256 = evidence_digest(evidence_file)?;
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
    SocialGraphIndexDlqReceiptStore::new(db)
        .adopt_legacy_physical_route(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, route, operator, &evidence_sha256)
        .await.map_err(|error| format!("Legacy route adoption refused [{}].", error.stable_code()))
}

fn evidence_digest(path: &str) -> Result<String, String> {
    let mut file = File::open(path).map_err(|_| "Cannot open reviewed evidence file.".to_owned())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 8192];
    let mut nonempty = false;
    loop {
        let read = file.read(&mut buffer).map_err(|_| "Cannot read reviewed evidence file.".to_owned())?;
        if read == 0 { break; }
        nonempty = true;
        hasher.update(&buffer[..read]);
    }
    if !nonempty {
        return Err("Reviewed evidence file must not be empty.".into());
    }
    Ok(format!("{:x}", hasher.finalize()))
}
