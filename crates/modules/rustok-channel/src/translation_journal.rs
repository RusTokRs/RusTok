use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, Statement, Value};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NameKind {
    Channel = 1,
    Policy = 2,
}

impl NameKind {
    pub(crate) const ALL: [Self; 2] = [Self::Channel, Self::Policy];

    pub(crate) fn table(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Channel => ("channels", "channel_translations", "channel_id"),
            Self::Policy => (
                "channel_resolution_policy_sets",
                "channel_resolution_policy_set_translations",
                "policy_set_id",
            ),
        }
    }

    pub(crate) fn from_code(code: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| *kind as i32 == code)
    }
}

/// All names and tombstones for a tenant allocate under the same row lock.
/// Updating the clock and inserting the change in the owner's transaction makes
/// the visible high water commit-ordered (unlike sequence allocation).
pub(crate) async fn record(
    txn: &DatabaseTransaction,
    tenant: Uuid,
    kind: NameKind,
    id: Uuid,
    locale: Option<&str>,
) -> Result<(), DbErr> {
    let row = txn
        .query_one_raw(statement(
            txn,
            "INSERT INTO channel_translation_clock(tenant_id, position) VALUES ($1, 1)
         ON CONFLICT (tenant_id) DO UPDATE SET position = channel_translation_clock.position + 1
         RETURNING position",
            [tenant.into()],
        ))
        .await?
        .ok_or_else(|| DbErr::Custom("Channel translation clock returned no position".into()))?;
    let position: i64 = row.try_get("", "position")?;
    txn.execute_raw(statement(
        txn,
        "INSERT INTO channel_translation_changes(tenant_id, position, kind, resource_id, locale, deleted)
         VALUES ($1, $2, $3, $4, $5, $6)",
        [
            tenant.into(),
            position.into(),
            (kind as i32).into(),
            id.into(),
            locale.map(str::to_owned).into(),
                locale.is_none().into(),
        ],
    ))
    .await?;
    Ok(())
}

pub(crate) fn statement(
    db: &impl ConnectionTrait,
    sql: &str,
    values: impl IntoIterator<Item = Value>,
) -> Statement {
    let backend = db.get_database_backend();
    let sql = if backend == DbBackend::Sqlite {
        sql.replace('$', "?")
    } else {
        sql.to_owned()
    };
    Statement::from_sql_and_values(backend, sql, values)
}
