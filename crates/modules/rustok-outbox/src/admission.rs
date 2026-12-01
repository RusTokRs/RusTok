//! Cooperative, schema-local FIFO for canonical relay admission.
//! Call only under the execution-policy writer fence, before event row locks.
use rustok_core::{Error, Result};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement, Value};
use uuid::Uuid;

const MAX_WAITERS: usize = 1024;
const WAIT_TTL_MS: i64 = 5_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Waiter {
    ticket: i64,
    incarnation: String,
    expires_at_ms: i64,
}

pub(crate) struct Turn {
    pub(crate) admitted: bool,
    pub(crate) contested: bool,
    expected: Vec<Waiter>,
}

fn statement(txn: &DatabaseTransaction, pg: &str, sqlite: &str, values: Vec<Value>) -> Statement {
    let backend = txn.get_database_backend();
    Statement::from_sql_and_values(
        backend,
        if backend == DatabaseBackend::Postgres {
            pg
        } else {
            sqlite
        },
        values,
    )
}

pub(crate) async fn reserve(txn: &DatabaseTransaction) -> Result<()> {
    match txn.get_database_backend() {
        DatabaseBackend::Postgres => {
            // Exclude direct queue writers during the complete read/write
            // witness; never wait behind DDL or a reverse-order writer.
            txn.execute_unprepared(
                "LOCK TABLE outbox_admission_waiters IN SHARE ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        DatabaseBackend::Sqlite => {} // policy admission owns the writer
        _ => {
            return Err(Error::Validation(
                "unsupported outbox admission backend".into(),
            ));
        }
    }
    Ok(())
}

async fn read(txn: &DatabaseTransaction) -> Result<Vec<Waiter>> {
    let rows = txn.query_all_raw(Statement::from_string(txn.get_database_backend(),
        "SELECT ticket, incarnation, expires_at_ms FROM outbox_admission_waiters ORDER BY ticket LIMIT 1025",
    )).await?;
    if rows.len() > MAX_WAITERS {
        return Err(Error::External(
            "outbox admission queue exceeds its bound".into(),
        ));
    }
    let mut result = Vec::with_capacity(rows.len());
    for row in rows {
        result.push(Waiter {
            ticket: row.try_get("", "ticket")?,
            incarnation: row.try_get("", "incarnation")?,
            expires_at_ms: row.try_get("", "expires_at_ms")?,
        });
    }
    Ok(result)
}

async fn remove(txn: &DatabaseTransaction, incarnation: &str) -> Result<()> {
    let result = txn
        .execute_raw(statement(
            txn,
            "DELETE FROM outbox_admission_waiters WHERE incarnation = $1",
            "DELETE FROM outbox_admission_waiters WHERE incarnation = ?1",
            vec![incarnation.to_owned().into()],
        ))
        .await?;
    if result.rows_affected() != 1 {
        return Err(Error::External(
            "outbox admission ticket removal mismatch".into(),
        ));
    }
    Ok(())
}

impl Turn {
    pub(crate) async fn verify(&self, txn: &DatabaseTransaction) -> Result<()> {
        if read(txn).await? != self.expected {
            return Err(Error::External(
                "outbox admission queue readback mismatch".into(),
            ));
        }
        Ok(())
    }
}

/// A ticket is a wait reservation, never an event permit. A caller that
/// finds no eligible work withdraws. A live head gets one claim when there
/// is competition; an uncontested caller may use the available batch.
/// The ticket survives empty polls, but expires unless the same incarnation
/// polls again. No SQL locks or event capacity survive a denied turn.
pub(crate) async fn request(
    txn: &DatabaseTransaction,
    incarnation: Uuid,
    now_ms: i64,
    has_work: bool,
    capacity: u64,
) -> Result<Turn> {
    let mut expected = read(txn).await?;
    let before = expected.len();
    expected.retain(|row| row.expires_at_ms > now_ms);
    let expired = txn
        .execute_raw(statement(
            txn,
            "DELETE FROM outbox_admission_waiters WHERE expires_at_ms <= $1",
            "DELETE FROM outbox_admission_waiters WHERE expires_at_ms <= ?1",
            vec![now_ms.into()],
        ))
        .await?;
    if expired.rows_affected() != (before - expected.len()) as u64 {
        return Err(Error::External(
            "outbox expired admission ticket cleanup mismatch".into(),
        ));
    }

    let owner = incarnation.to_string();
    let position = expected.iter().position(|row| row.incarnation == owner);
    let mut admitted = false;
    let mut contested = false;
    if !has_work {
        if let Some(position) = position {
            remove(txn, &owner).await?;
            expected.remove(position);
        }
    } else if capacity > 0 && (expected.is_empty() || position == Some(0)) {
        admitted = true;
        contested = expected.len() > 1;
        if position == Some(0) {
            remove(txn, &owner).await?;
            expected.remove(0);
        }
    } else {
        let expiry = now_ms
            .checked_add(WAIT_TTL_MS)
            .ok_or_else(|| Error::External("outbox admission ticket expiry overflow".into()))?;
        if let Some(position) = position {
            let changed = txn
                .execute_raw(statement(
                    txn,
                    "UPDATE outbox_admission_waiters SET expires_at_ms = $1 WHERE incarnation = $2",
                    "UPDATE outbox_admission_waiters SET expires_at_ms = ?1 WHERE incarnation = ?2",
                    vec![expiry.into(), owner.clone().into()],
                ))
                .await?;
            if changed.rows_affected() != 1 {
                return Err(Error::External(
                    "outbox admission ticket renewal mismatch".into(),
                ));
            }
            expected[position].expires_at_ms = expiry;
        } else if expected.len() < MAX_WAITERS {
            // Ticket order is monotonic within a nonempty queue; an empty
            // queue has no outstanding order to preserve.
            let ticket = expected
                .last()
                .map_or(0, |row| row.ticket)
                .checked_add(1)
                .ok_or_else(|| Error::External("outbox admission ticket exhausted".into()))?;
            let changed = txn.execute_raw(statement(txn,
                "INSERT INTO outbox_admission_waiters (ticket, incarnation, expires_at_ms) VALUES ($1, $2, $3)",
                "INSERT INTO outbox_admission_waiters (ticket, incarnation, expires_at_ms) VALUES (?1, ?2, ?3)",
                vec![ticket.into(), owner.clone().into(), expiry.into()])).await?;
            if changed.rows_affected() != 1 {
                return Err(Error::External(
                    "outbox admission ticket insertion mismatch".into(),
                ));
            }
            expected.push(Waiter {
                ticket,
                incarnation: owner,
                expires_at_ms: expiry,
            });
        }
        // At the bound, return without admission rather than overtake
        // existing waiters or allocate unbounded durable state.
    }
    let turn = Turn {
        admitted,
        contested,
        expected,
    };
    turn.verify(txn).await?;
    Ok(turn)
}
