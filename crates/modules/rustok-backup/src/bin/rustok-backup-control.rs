use rustok_backup::{ControlDatabaseConfig, RecoveryLedger};
use std::io;
use uuid::Uuid;

async fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args = std::env::args_os()
        .skip(1)
        .map(|value| {
            value
                .into_string()
                .map_err(|_| io::Error::other("arguments must be UTF-8"))
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    match args.as_slice() {
        [command, confirm] if command == "init" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::initialize(ControlDatabaseConfig::from_env()?).await?;
            ledger.close().await?;
            println!("independent Backup control ledger initialized");
        }
        [command, confirm] if command == "init-catalog" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            ledger.initialize_catalog().await?;
            ledger.close().await?;
            println!("independent Backup catalog initialized");
        }
        [command, confirm] if command == "init-vaults" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            ledger.initialize_vaults().await?;
            ledger.close().await?;
            println!("independent Backup vault schema initialized");
        }
        [command, flag, digest] if command == "archive" && flag == "--sha256" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let record = ledger.archive(digest).await;
            ledger.close().await?;
            let record = record?.ok_or_else(|| io::Error::other("archive not found"))?;
            println!("{}", serde_json::to_string_pretty(&record)?);
        }
        [command] if command == "archives" => {
            list_archives(None).await?;
        }
        [command, flag, cursor] if command == "archives" && flag == "--after" => {
            list_archives(Some(cursor)).await?;
        }
        [command, flag, id] if command == "status" && flag == "--operation-id" => {
            let id = Uuid::parse_str(id)?;
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let status = ledger.status(id).await;
            ledger.close().await?;
            let operation =
                status?.ok_or_else(|| io::Error::other("recovery operation not found"))?;
            println!("{}", serde_json::to_string_pretty(&operation)?);
        }
        _ => {
            return Err(io::Error::other(
                "usage: rustok-backup-control init --confirm | init-catalog --confirm | init-vaults --confirm | status --operation-id <uuid> | archive --sha256 <sha256> | archives [--after <sha256>]",
            )
            .into());
        }
    }
    Ok(())
}

async fn list_archives(
    after: Option<&str>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
    let page = ledger.archives(after, 100).await;
    ledger.close().await?;
    println!("{}", serde_json::to_string_pretty(&page?)?);
    Ok(())
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("Backup control command refused: {error}");
        std::process::exit(1);
    }
}
