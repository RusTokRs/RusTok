//! Owner-local binding of verified archive copies to explicitly admitted local vaults.

use super::{
    ConnectionTrait, LedgerError, RecoveryLedger, Result, TransactionTrait, stmt, valid_sha256,
    verify_pin,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const SCHEMA: &str = r#"
CREATE TABLE backup_control.vaults (
  vault_id uuid PRIMARY KEY,
  root_device text NOT NULL CHECK (root_device ~ '^[0-9]{1,20}$'),
  root_inode text NOT NULL CHECK (root_inode ~ '^[0-9]{1,20}$'),
  UNIQUE(root_device,root_inode)
);
CREATE TABLE backup_control.archive_copies (
  archive_sha256 text COLLATE "C" NOT NULL REFERENCES backup_control.archives(archive_sha256),
  vault_id uuid NOT NULL REFERENCES backup_control.vaults(vault_id),
  registered_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
  PRIMARY KEY(archive_sha256,vault_id)
);
CREATE TRIGGER immutable_backup_vault BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.vaults
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
CREATE TRIGGER immutable_backup_copy BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.archive_copies
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
"#;

/// Host-local mount observation, not proof of independent physical hardware.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultPin {
    pub vault_id: Uuid,
    pub root_device: u64,
    pub root_inode: u64,
}

impl VaultPin {
    pub fn observed(vault_id: &str, root_device: u64, root_inode: u64) -> Result<Self> {
        let pin = Self {
            vault_id: Uuid::parse_str(vault_id).map_err(|_| LedgerError::Invalid)?,
            root_device,
            root_inode,
        };
        pin.validate()?;
        Ok(pin)
    }

    fn validate(&self) -> Result<()> {
        if self.vault_id.is_nil() || self.root_inode == 0 {
            return Err(LedgerError::Invalid);
        }
        Ok(())
    }
}

/// Historical publication record. Every actual read must reverify the bytes;
/// a database row alone is not a current availability receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveCopy {
    pub archive_sha256: String,
    pub vault: VaultPin,
    pub registered_at: String,
}

impl RecoveryLedger {
    pub async fn initialize_vaults(&self) -> Result<()> {
        let tx = self.db.begin().await?;
        verify_pin(&tx, &self.pin).await?;
        tx.execute_unprepared("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('rustok-backup-control-init'),1)").await?;
        let row = tx.query_one_raw(stmt("SELECT pg_catalog.to_regclass('backup_control.vaults') IS NOT NULL OR pg_catalog.to_regclass('backup_control.archive_copies') IS NOT NULL AS occupied", [])).await?.ok_or(LedgerError::Placement)?;
        if row.try_get::<bool>("", "occupied")? {
            tx.rollback().await?;
            return Err(LedgerError::CatalogAlreadyInitialized);
        }
        tx.execute_unprepared(SCHEMA).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Explicit enrollment from an independently configured local root. No
    /// arbitrary paths or credentials are accepted or stored by the owner.
    pub async fn register_vault(&self, pin: &VaultPin) -> Result<()> {
        pin.validate()?;
        let tx = self.db.begin().await?;
        verify_pin(&tx, &self.pin).await?;
        tx.execute_raw(stmt("INSERT INTO backup_control.vaults(vault_id,root_device,root_inode) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING", [pin.vault_id.into(),pin.root_device.to_string().into(),pin.root_inode.to_string().into()])).await?;
        if !matches_vault(&tx, pin).await? {
            tx.rollback().await?;
            return Err(LedgerError::Placement);
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn require_vault(&self, pin: &VaultPin) -> Result<()> {
        pin.validate()?;
        let tx = self.db.begin().await?;
        verify_pin(&tx, &self.pin).await?;
        if !matches_vault(&tx, pin).await? {
            tx.rollback().await?;
            return Err(LedgerError::Placement);
        }
        tx.commit().await?;
        Ok(())
    }

    /// Trusted archive adapter calls after durable verified readback.
    pub async fn record_copy(&self, sha: &str, pin: &VaultPin) -> Result<ArchiveCopy> {
        pin.validate()?;
        if !valid_sha256(sha) {
            return Err(LedgerError::Invalid);
        }
        let tx = self.db.begin().await?;
        verify_pin(&tx, &self.pin).await?;
        if !matches_vault(&tx, pin).await? {
            tx.rollback().await?;
            return Err(LedgerError::Placement);
        }
        let archive = tx
            .query_one_raw(stmt(
                "SELECT 1 FROM backup_control.archives WHERE archive_sha256=$1",
                [sha.to_owned().into()],
            ))
            .await?;
        if archive.is_none() {
            tx.rollback().await?;
            return Err(LedgerError::Missing);
        }
        tx.execute_raw(stmt("INSERT INTO backup_control.archive_copies(archive_sha256,vault_id) VALUES ($1,$2) ON CONFLICT DO NOTHING", [sha.to_owned().into(),pin.vault_id.into()])).await?;
        let record = load_copy(&tx, sha, pin)
            .await?
            .ok_or(LedgerError::Missing)?;
        tx.commit().await?;
        Ok(record)
    }

    pub async fn archive_copy(&self, sha: &str, pin: &VaultPin) -> Result<Option<ArchiveCopy>> {
        pin.validate()?;
        if !valid_sha256(sha) {
            return Err(LedgerError::Invalid);
        }
        let tx = self.db.begin().await?;
        verify_pin(&tx, &self.pin).await?;
        if !matches_vault(&tx, pin).await? {
            tx.rollback().await?;
            return Err(LedgerError::Placement);
        }
        let copy = load_copy(&tx, sha, pin).await?;
        tx.commit().await?;
        Ok(copy)
    }
}

async fn matches_vault(tx: &impl ConnectionTrait, pin: &VaultPin) -> Result<bool> {
    let row = tx
        .query_one_raw(stmt(
            "SELECT root_device,root_inode FROM backup_control.vaults WHERE vault_id=$1",
            [pin.vault_id.into()],
        ))
        .await?;
    match row {
        Some(row) => Ok(
            row.try_get::<String>("", "root_device")? == pin.root_device.to_string()
                && row.try_get::<String>("", "root_inode")? == pin.root_inode.to_string(),
        ),
        None => Ok(false),
    }
}

async fn load_copy(
    tx: &impl ConnectionTrait,
    sha: &str,
    pin: &VaultPin,
) -> Result<Option<ArchiveCopy>> {
    let row = tx.query_one_raw(stmt("SELECT pg_catalog.to_char(registered_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS recorded_at FROM backup_control.archive_copies WHERE archive_sha256=$1 AND vault_id=$2", [sha.to_owned().into(), pin.vault_id.into()])).await?;
    row.map(|r| {
        Ok(ArchiveCopy {
            archive_sha256: sha.to_owned(),
            vault: pin.clone(),
            registered_at: r.try_get("", "recorded_at")?,
        })
    })
    .transpose()
}
