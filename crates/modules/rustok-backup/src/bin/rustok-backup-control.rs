use rustok_backup::{
    ControlDatabaseConfig, HoldReason, HoldRequest, RecoveryLedger, RetentionPolicy, ScheduleChange,
};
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
        [command, confirm] if command == "init-recovery-claims" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let result = ledger.initialize_recovery_claims().await;
            ledger.close().await?;
            result?;
            println!("independent Backup recovery target claim schema initialized");
        }
        [command, confirm] if command == "init-catalog" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            ledger.initialize_catalog().await?;
            ledger.close().await?;
            println!("independent Backup catalog initialized");
        }
        [command, confirm] if command == "init-catalog-passports" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            ledger.initialize_catalog_passports().await?;
            ledger.close().await?;
            println!("independent Backup catalog passport schema initialized");
        }
        [command, confirm] if command == "init-vaults" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            ledger.initialize_vaults().await?;
            ledger.close().await?;
            println!("independent Backup vault schema initialized");
        }
        [command, confirm] if command == "init-schedule" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            ledger.initialize_schedule().await?;
            ledger.close().await?;
            println!("independent Backup schedule schema initialized");
        }
        [command, confirm] if command == "init-manual-requests" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            ledger.initialize_manual_requests().await?;
            ledger.close().await?;
            println!("independent Backup manual request schema initialized");
        }
        [command, confirm] if command == "init-manual-claims" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            ledger.initialize_manual_claims().await?;
            ledger.close().await?;
            println!("independent Backup manual claim origin initialized");
        }
        [command, flag, id] if command == "manual-request-status" && flag == "--request-id" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let status = ledger.manual_capture_status(Uuid::parse_str(id)?).await;
            ledger.close().await?;
            println!("{}", serde_json::to_string_pretty(&status?)?);
        }
        [command, confirm] if command == "init-capture-publication" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            ledger.initialize_capture_publication().await?;
            ledger.close().await?;
            println!("independent Backup capture publication schema initialized");
        }
        [command, confirm] if command == "init-writer-drain" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            ledger.initialize_writer_drain().await?;
            ledger.close().await?;
            println!("independent Backup writer drain schema initialized");
        }
        [command, confirm] if command == "init-writer-reconciliation" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            ledger.initialize_writer_reconciliation().await?;
            ledger.close().await?;
            println!("independent Backup writer reconciliation schema initialized");
        }
        [command, flag, id] if command == "writer-drain-status" && flag == "--claim-id" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let result = ledger.writer_drain_status(Uuid::parse_str(id)?).await;
            ledger.close().await?;
            println!("{}", serde_json::to_string_pretty(&result?)?);
        }
        [command, flag, id] if command == "capture-publication" && flag == "--claim-id" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let result = ledger.capture_publication(Uuid::parse_str(id)?).await;
            ledger.close().await?;
            println!("{}", serde_json::to_string_pretty(&result?)?);
        }
        [command] if command == "schedule-status" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let status = ledger.schedule_status().await;
            ledger.close().await?;
            println!("{}", serde_json::to_string_pretty(&status?)?);
        }
        [
            command,
            request_flag,
            request,
            actor_flag,
            actor,
            revision_flag,
            revision,
            enabled_flag,
            enabled,
            first_flag,
            first,
            interval_flag,
            interval,
            vault_flag,
            vault,
        ] if command == "schedule-set"
            && request_flag == "--request-id"
            && actor_flag == "--actor-id"
            && revision_flag == "--expected-revision"
            && enabled_flag == "--enabled"
            && first_flag == "--first-due-epoch"
            && interval_flag == "--interval-hours"
            && vault_flag == "--vault-id" =>
        {
            let change = ScheduleChange {
                request_id: Uuid::parse_str(request)?,
                actor_id: Uuid::parse_str(actor)?,
                expected_revision: revision.parse()?,
                enabled: enabled.parse()?,
                first_due_epoch: first.parse()?,
                interval_hours: interval.parse()?,
                vault_id: Uuid::parse_str(vault)?,
            };
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let result = ledger.change_schedule(&change).await;
            ledger.close().await?;
            println!("{}", serde_json::to_string_pretty(&result?)?);
        }
        [command, claim_flag, claim, actor_flag, actor, confirm]
            if command == "capture-abandon"
                && claim_flag == "--claim-id"
                && actor_flag == "--actor-id"
                && confirm == "--confirm-no-capture-running" =>
        {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let result = ledger
                .abandon_claim(Uuid::parse_str(claim)?, Uuid::parse_str(actor)?)
                .await;
            ledger.close().await?;
            println!("{}", serde_json::to_string_pretty(&result?)?);
        }
        [command, confirm] if command == "init-retention" && confirm == "--confirm" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            ledger.initialize_retention().await?;
            ledger.close().await?;
            println!("independent Backup retention schema initialized");
        }
        [
            command,
            sha_flag,
            sha,
            id_flag,
            id,
            actor_flag,
            actor,
            reason_flag,
            reason,
        ] if command == "hold"
            && sha_flag == "--archive-sha256"
            && id_flag == "--hold-id"
            && actor_flag == "--actor-id"
            && reason_flag == "--reason" =>
        {
            let request = HoldRequest {
                hold_id: Uuid::parse_str(id)?,
                archive_sha256: sha.clone(),
                actor_id: Uuid::parse_str(actor)?,
                reason: HoldReason::parse(reason)?,
            };
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let record = ledger.hold(&request).await;
            ledger.close().await?;
            println!("{}", serde_json::to_string_pretty(&record?)?);
        }
        [
            command,
            sha_flag,
            sha,
            id_flag,
            id,
            actor_flag,
            actor,
            confirm,
        ] if command == "release-hold"
            && sha_flag == "--archive-sha256"
            && id_flag == "--hold-id"
            && actor_flag == "--actor-id"
            && confirm == "--confirm" =>
        {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let record = ledger
                .release_hold(sha, Uuid::parse_str(id)?, Uuid::parse_str(actor)?)
                .await;
            ledger.close().await?;
            println!("{}", serde_json::to_string_pretty(&record?)?);
        }
        [command, flag, id] if command == "hold-status" && flag == "--hold-id" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let record = ledger.hold_status(Uuid::parse_str(id)?).await;
            ledger.close().await?;
            let record = record?.ok_or_else(|| io::Error::other("hold not found"))?;
            println!("{}", serde_json::to_string_pretty(&record)?);
        }
        [command, flag, sha] if command == "archive-holds" && flag == "--archive-sha256" => {
            list_holds(sha, None).await?;
        }
        [command, flag, sha, after_flag, after]
            if command == "archive-holds"
                && flag == "--archive-sha256"
                && after_flag == "--after" =>
        {
            list_holds(sha, Some(Uuid::parse_str(after)?)).await?;
        }
        [command, count_flag, count, age_flag, age]
            if command == "retention-preview"
                && count_flag == "--keep-latest"
                && age_flag == "--minimum-age-days" =>
        {
            retention_preview(count, age, None).await?;
        }
        [command, count_flag, count, age_flag, age, after_flag, after]
            if command == "retention-preview"
                && count_flag == "--keep-latest"
                && age_flag == "--minimum-age-days"
                && after_flag == "--after" =>
        {
            retention_preview(count, age, Some(after)).await?;
        }
        [command, flag, digest] if command == "archive" && flag == "--sha256" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let record = ledger.archive(digest).await;
            ledger.close().await?;
            let record = record?.ok_or_else(|| io::Error::other("archive not found"))?;
            println!("{}", serde_json::to_string_pretty(&record)?);
        }
        [command, flag, digest] if command == "archive-passport" && flag == "--sha256" => {
            let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
            let passport = ledger.archive_passport(digest).await;
            ledger.close().await?;
            let passport = passport?.ok_or_else(|| io::Error::other("archive not found"))?;
            println!("{}", serde_json::to_string_pretty(&passport)?);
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
                "usage: rustok-backup-control init --confirm | init-recovery-claims --confirm | init-catalog --confirm | init-catalog-passports --confirm | archive-passport --sha256 <sha256> | init-vaults --confirm | status --operation-id <uuid> | archive --sha256 <sha256> | archives [--after <sha256>] | init-retention --confirm | hold --archive-sha256 <sha256> --hold-id <uuid> --actor-id <uuid> --reason <manual|investigation|recovery_drill> | release-hold --archive-sha256 <sha256> --hold-id <uuid> --actor-id <uuid> --confirm | hold-status --hold-id <uuid> | archive-holds --archive-sha256 <sha256> [--after <uuid>] | retention-preview --keep-latest <count> --minimum-age-days <days> [--after <sha256>] | init-schedule --confirm | init-manual-requests --confirm | init-manual-claims --confirm | manual-request-status --request-id <uuid> | init-capture-publication --confirm | init-writer-drain --confirm | init-writer-reconciliation --confirm | writer-drain-status --claim-id <uuid> | capture-publication --claim-id <uuid> | schedule-status | schedule-set --request-id <uuid> --actor-id <uuid> --expected-revision <n> --enabled <true|false> --first-due-epoch <utc-seconds> --interval-hours <hours> --vault-id <uuid> | capture-abandon --claim-id <uuid> --actor-id <uuid> --confirm-no-capture-running",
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

async fn list_holds(
    sha: &str,
    after: Option<Uuid>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
    let page = ledger.archive_holds(sha, after, 100).await;
    ledger.close().await?;
    println!("{}", serde_json::to_string_pretty(&page?)?);
    Ok(())
}

async fn retention_preview(
    count: &str,
    age: &str,
    after: Option<&str>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let policy = RetentionPolicy {
        keep_latest: count.parse()?,
        minimum_age_days: age.parse()?,
    };
    let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env()?).await?;
    let review = ledger.retention_review(&policy, after, 100).await;
    ledger.close().await?;
    println!("{}", serde_json::to_string_pretty(&review?)?);
    Ok(())
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("Backup control command refused: {error}");
        std::process::exit(1);
    }
}
