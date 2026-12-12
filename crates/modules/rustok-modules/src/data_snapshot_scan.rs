//! Owner-local scheduling checkpoints. A cursor is never deletion authority.
//! Concurrent scans may overlap; compare-and-set advancement cannot rewind a
//! checkpoint written by another scanner. Wrap revisits retained/failed work.

use sea_orm::{ConnectionTrait, DatabaseConnection, DbErr, Statement, TransactionTrait};
use uuid::Uuid;

use crate::backend::{SupportedBackend, set_tenant_scope};

#[derive(Clone, Copy)]
pub(crate) enum SnapshotScanKind {
    Collection,
    CopyIntent,
}

impl SnapshotScanKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Collection => "collection",
            Self::CopyIntent => "copy_intent",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScanPosition {
    pub rank: i32,
    pub id: Uuid,
}

pub(crate) struct ScanCheckpoint {
    pub position: Option<ScanPosition>,
    revision: i64,
}

pub(crate) async fn load_scan_checkpoint_on<C: ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    kind: SnapshotScanKind,
) -> Result<ScanCheckpoint, DbErr> {
    let backend = SupportedBackend::new(db.get_database_backend())?;
    let mark = |n| backend.placeholder(n);
    // No insertion is necessary for the initial page. A missing row has
    // revision zero; first writers compete through the unique key below.
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT revision, after_rank, after_id
                 FROM module_artifact_data_snapshot_scan_cursors
                 WHERE tenant_id = {} AND scan_kind = {}",
                mark(1),
                mark(2)
            ),
            vec![backend.uuid_value(tenant_id), kind.as_str().into()],
        ))
        .await?;
    let Some(row) = row else {
        return Ok(ScanCheckpoint {
            position: None,
            revision: 0,
        });
    };
    let revision: i64 = row.try_get("", "revision")?;
    let rank: Option<i32> = row.try_get("", "after_rank")?;
    let id = backend.optional_uuid_from_row(&row, "after_id")?;
    let position = match (rank, id) {
        (None, None) => None,
        (Some(rank @ 0..=2), Some(id)) if !id.is_nil() => Some(ScanPosition { rank, id }),
        _ => return Err(DbErr::Custom("invalid snapshot scan cursor".into())),
    };
    if revision <= 0
        || matches!(kind, SnapshotScanKind::CopyIntent)
            && position.is_some_and(|position| position.rank != 0)
    {
        return Err(DbErr::Custom(
            "invalid snapshot scan revision or rank".into(),
        ));
    }
    Ok(ScanCheckpoint { position, revision })
}

/// Advance only after the caller examined the page (including failed and
/// retained entries). The cursor row is advisory scheduling state, so losing
/// a CAS to another scanner is normal; it must not overwrite their progress.
pub(crate) async fn advance_scan_checkpoint(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    kind: SnapshotScanKind,
    checkpoint: &ScanCheckpoint,
    next: Option<ScanPosition>,
) -> Result<(), DbErr> {
    let transaction = db.begin().await?;
    set_tenant_scope(&transaction, tenant_id).await?;
    let backend = SupportedBackend::new(transaction.get_database_backend())?;
    let mark = |n| backend.placeholder(n);
    let revision = checkpoint
        .revision
        .checked_add(1)
        .ok_or_else(|| DbErr::Custom("snapshot scan revision exhausted".into()))?;
    let mut values = vec![
        backend.uuid_value(tenant_id),
        kind.as_str().into(),
        revision.into(),
        next.map(|position| position.rank).into(),
        backend.optional_uuid_value(next.map(|position| position.id)),
    ];
    let sql = if checkpoint.revision == 0 {
        format!(
            "INSERT INTO module_artifact_data_snapshot_scan_cursors
            (tenant_id, scan_kind, revision, after_rank, after_id)
            VALUES ({}, {}, {}, {}, {})
            ON CONFLICT (tenant_id, scan_kind) DO NOTHING",
            mark(1),
            mark(2),
            mark(3),
            mark(4),
            mark(5)
        )
    } else {
        values.push(checkpoint.revision.into());
        format!(
            "UPDATE module_artifact_data_snapshot_scan_cursors
            SET revision = {}, after_rank = {}, after_id = {}
            WHERE tenant_id = {} AND scan_kind = {} AND revision = {}",
            mark(3),
            mark(4),
            mark(5),
            mark(1),
            mark(2),
            mark(6)
        )
    };
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            sql,
            values,
        ))
        .await?;
    transaction.commit().await?;
    Ok(())
}
