#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::{collections::BTreeMap, env, fs::File, io::Read, process::ExitCode, time::Duration};

use pgwire_replication::lsn::Lsn;
use rustok_iggy::postgres_journal::{PostgresEventJournal, PostgresJournalTransport};
use rustok_iggy::{IggyConfig, IggyDrainObserver};
use sea_orm::{ConnectOptions, Database};
use serde::Deserialize;
use uuid::Uuid;

const DATABASE_URL_ENV: &str = "RUSTOK_IGGY_JOURNAL_DATABASE_URL";
const USAGE: &str = "Usage: rustok-iggy-journal <initialize-checkpoint|begin-drain|drain-status> <slot> <publication>\n\
                   Or: rustok-iggy-journal cancel-drain <slot> <publication> <boundary-lsn>\n\
                   Or: rustok-iggy-journal enroll-fresh-subscriptions <slot> <publication> <manifest.json> <operator-uuid> --attest-offline\n\
                   Or: rustok-iggy-journal prepare-initial-subscriptions <slot> <publication> <manifest.json> <operator-uuid> --attest-offline\n\
                   Or: rustok-iggy-journal inspect-subscription-route <config.json>\n\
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
    if let ["inspect-subscription-route", config] = args.as_slice() {
        return IggyDrainObserver::inspect_route(read_subscription_document(config)?)
            .await
            .map_err(|error| error.to_string());
    }
    if let [
        command,
        slot,
        publication,
        manifest,
        operator,
        "--attest-offline",
    ] = args.as_slice()
    {
        match *command {
            "enroll-fresh-subscriptions" => {
                return enroll_fresh_subscriptions(slot, publication, manifest, operator, false)
                    .await;
            }
            "prepare-initial-subscriptions" => {
                return enroll_fresh_subscriptions(slot, publication, manifest, operator, true)
                    .await;
            }
            _ => {}
        }
    }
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubscriptionManifest {
    route: String,
    config: IggyConfig,
    required_groups: Vec<RequiredSubscription>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequiredSubscription {
    topic: String,
    group: String,
}

fn required_inventory(
    groups: Vec<RequiredSubscription>,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    let mut inventory = BTreeMap::<String, Vec<String>>::new();
    for group in groups {
        let names = inventory.entry(group.topic).or_default();
        if names.contains(&group.group) {
            return Err("Duplicate required subscription in manifest.".into());
        }
        names.push(group.group);
    }
    Ok(inventory)
}

fn read_subscription_document<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, String> {
    const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
    let file = File::open(path).map_err(|_| "Could not open subscription document.")?;
    let metadata = file
        .metadata()
        .map_err(|_| "Could not inspect subscription document.")?;
    if !metadata.is_file() || metadata.len() > MAX_MANIFEST_BYTES {
        return Err("Subscription document must be a regular file of at most 1 MiB.".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read subscription document.")?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("Subscription document exceeds the size limit.".into());
    }
    // Parsing errors can contain connector secrets.
    serde_json::from_slice(&bytes).map_err(|_| "Invalid subscription document.".into())
}

async fn enroll_fresh_subscriptions(
    slot: &str,
    publication: &str,
    path: &str,
    operator: &str,
    prepare_initial: bool,
) -> Result<String, String> {
    let operator = Uuid::parse_str(operator)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or("Enrollment requires a non-nil operator UUID.")?;
    let manifest: SubscriptionManifest = read_subscription_document(path)?;
    let required = required_inventory(manifest.required_groups)?;
    let transport = connect(slot).await?;
    let broker = IggyDrainObserver::connect(manifest.config, &manifest.route)
        .await
        .map_err(|error| error.to_string())?;
    let recorded = if prepare_initial {
        transport
            .prepare_initial_subscription_inventory(publication, &broker, &required, operator)
            .await
    } else {
        transport
            .record_fresh_subscription_inventory(publication, &broker, &required, operator)
            .await
    };
    let closed = broker.shutdown().await;
    match (recorded, closed) {
        (Ok(()), Ok(())) if prepare_initial => Ok(
            "Initial Iggy subscription inventory prepared. The checkpoint remains unbound.".into(),
        ),
        (Ok(()), Ok(())) => {
            Ok("Fresh Iggy subscription inventory recorded. Admission remains closed.".into())
        }
        (Ok(()), Err(error)) => Err(format!(
            "Inventory committed or confirmed, but observer shutdown failed: {error}. Inspect persisted evidence before continuing."
        )),
        (Err(error), Ok(())) => Err(error.to_string()),
        (Err(error), Err(cleanup)) => {
            Err(format!("{error}; observer shutdown also failed: {cleanup}"))
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_subscription_inventory_rejects_duplicates() {
        let parse = |input: &str| serde_json::from_str::<Vec<RequiredSubscription>>(input).unwrap();
        assert!(
            required_inventory(parse(
                r#"[{"topic":"domain","group":"owner"},{"topic":"domain","group":"owner"}]"#
            ))
            .is_err()
        );
        let inventory = required_inventory(parse(
            r#"[{"topic":"domain","group":"owner"},{"topic":"system","group":"owner"}]"#,
        ))
        .unwrap();
        assert_eq!(inventory.len(), 2);
    }
}
