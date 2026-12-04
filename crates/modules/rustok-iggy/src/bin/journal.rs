#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::{env, process::ExitCode, time::Duration};

use rustok_iggy::postgres_journal::{PostgresEventJournal, PostgresJournalTransport};
use sea_orm::{ConnectOptions, Database};

const DATABASE_URL_ENV: &str = "RUSTOK_IGGY_JOURNAL_DATABASE_URL";
const USAGE: &str = "Usage: rustok-iggy-journal initialize-checkpoint <slot> <publication>\n\
                   Set RUSTOK_IGGY_JOURNAL_DATABASE_URL to the writer's PostgreSQL URL.";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let result = match args.as_slice() {
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        [command, slot, publication] if command == "initialize-checkpoint" => {
            match (slot.to_str(), publication.to_str()) {
                (Some(slot), Some(publication)) => initialize_checkpoint(slot, publication).await,
                _ => Err("Slot and publication must be valid UTF-8.".into()),
            }
        }
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => {
            println!("Iggy journal checkpoint initialized.");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn initialize_checkpoint(slot: &str, publication: &str) -> Result<(), String> {
    let journal = PostgresEventJournal::new(slot).map_err(|error| error.to_string())?;
    let url = env::var(DATABASE_URL_ENV)
        .map_err(|_| format!("Set {DATABASE_URL_ENV} to the writer's PostgreSQL URL."))?;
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
    let transport =
        PostgresJournalTransport::new(db, journal).map_err(|error| error.to_string())?;
    transport
        .initialize_checkpoint(publication)
        .await
        .map_err(|error| error.to_string())
}
