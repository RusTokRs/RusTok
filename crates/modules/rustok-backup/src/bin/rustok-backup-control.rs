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
                "usage: rustok-backup-control init --confirm | status --operation-id <uuid>",
            )
            .into());
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("Backup control command refused: {error}");
        std::process::exit(1);
    }
}
