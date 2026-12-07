#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::{env, process::ExitCode, time::Duration};

use pgwire_replication::lsn::Lsn;
use rustok_iggy::postgres_journal::{PostgresEventJournal, PostgresJournalTransport};
use sea_orm::{ConnectOptions, Database};

const DATABASE_URL_ENV: &str = "RUSTOK_IGGY_JOURNAL_DATABASE_URL";
const USAGE: &str = "Usage: rustok-iggy-journal <initialize-checkpoint|begin-drain|drain-status> <slot> <publication>\n\
                   Or: rustok-iggy-journal cancel-drain <slot> <publication> <boundary-lsn>\n\
                   Set RUSTOK_IGGY_JOURNAL_DATABASE_URL to the writer's PostgreSQL URL.";

enum JournalCommand {
    Initialize,
    BeginDrain,
    DrainStatus,
    CancelDrain(Lsn),
}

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
    let (command, slot, publication) = match args.as_slice() {
        ["initialize-checkpoint", slot, publication] => {
            (JournalCommand::Initialize, slot, publication)
        }
        ["begin-drain", slot, publication] => (JournalCommand::BeginDrain, slot, publication),
        ["drain-status", slot, publication] => (JournalCommand::DrainStatus, slot, publication),
        ["cancel-drain", slot, publication, boundary] => {
            let position = Lsn::parse(boundary).map_err(|error| error.to_string())?;
            if position == Lsn::ZERO || position.to_string() != *boundary {
                return Err("Use the exact boundary LSN printed by begin-drain.".into());
            }
            (JournalCommand::CancelDrain(position), slot, publication)
        }
        _ => return Err(USAGE.into()),
    };
    let transport = connect(slot).await?;
    let message = match command {
        JournalCommand::Initialize => transport
            .initialize_checkpoint(publication)
            .await
            .map(|()| "Iggy journal checkpoint initialized.".into()),
        JournalCommand::BeginDrain => transport
            .begin_drain(publication)
            .await
            .map(|through| format!("Iggy write admission closed through WAL position {through}.")),
        JournalCommand::DrainStatus => transport.drain_status(publication).await.map(|status| {
            status.map_or_else(
                || "Iggy write admission is open.".into(),
                |status| {
                    format!(
                        "WAL boundary {}, slot confirmed {}, WAL drain confirmed {}.",
                        status.through,
                        status.confirmed,
                        status.wal_confirmed()
                    )
                },
            )
        }),
        JournalCommand::CancelDrain(through) => transport
            .cancel_drain(publication, through)
            .await
            .map(|()| "Iggy write admission reopened.".into()),
    };
    message.map_err(|error| error.to_string())
}

async fn connect(slot: &str) -> Result<PostgresJournalTransport, String> {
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
    PostgresJournalTransport::new(db, journal).map_err(|error| error.to_string())
}
