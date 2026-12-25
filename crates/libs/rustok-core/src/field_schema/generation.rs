//! Shared native serialization protocol for co-located attached schemas.
//!
//! Historical owners retain their schema/value tables. Schema mutations take
//! the exclusive generation fence; owner writes observe before validation and
//! confirm under a shared fence as their final transaction step. This avoids
//! acquiring the global row before tenant, policy or aggregate locks. A
//! concurrent schema mutation makes the old write roll back, never commit
//! values validated against a superseded schema.
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, DbErr, Statement};

pub const FIELD_DEFINITION_CACHE_GENERATION_TABLE: &str = "flex_field_definition_cache_generation";
const SINGLETON_ID: i32 = 1;

#[derive(Clone, Copy)]
enum Lock {
    Observe,
    Shared,
    Exclusive,
}

async fn generation(tx: &DatabaseTransaction, lock: Lock) -> Result<i64, DbErr> {
    let backend = tx.get_database_backend();
    if backend == DatabaseBackend::Sqlite && !matches!(lock, Lock::Observe) {
        tx.execute_raw(Statement::from_string(backend, format!(
            "UPDATE {FIELD_DEFINITION_CACHE_GENERATION_TABLE} SET generation = generation WHERE id = {SINGLETON_ID}"
        ))).await?;
    }
    let suffix = match (backend, lock) {
        (_, Lock::Observe) | (DatabaseBackend::Sqlite, _) => "",
        (DatabaseBackend::Postgres, Lock::Shared) => " FOR SHARE",
        (DatabaseBackend::MySql, Lock::Shared) => " LOCK IN SHARE MODE",
        (_, Lock::Shared | Lock::Exclusive) => " FOR UPDATE",
    };
    let row = tx.query_one_raw(Statement::from_string(backend, format!(
        "SELECT generation FROM {FIELD_DEFINITION_CACHE_GENERATION_TABLE} WHERE id = {SINGLETON_ID}{suffix}"
    ))).await?.ok_or_else(|| DbErr::Custom("Flex field-definition generation singleton is missing".into()))?;
    let generation: i64 = row.try_get("", "generation")?;
    if generation < 0 {
        return Err(DbErr::Custom(
            "Flex field-definition generation must remain non-negative".into(),
        ));
    }
    Ok(generation)
}

/// Shared native fence for definitions writers, retained by Flex's adapter.
pub async fn lock_exclusive_in_tx(tx: &DatabaseTransaction) -> Result<i64, DbErr> {
    generation(tx, Lock::Exclusive).await
}

/// The observed global generation is not an aggregate or Translation revision.
/// It must be sampled before the historical owner reads its active definitions
/// and confirmed on the same transaction after all owner mutations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldSchemaGeneration(i64);

impl FieldSchemaGeneration {
    pub async fn observe_in_tx(tx: &DatabaseTransaction) -> Result<Self, DbErr> {
        Ok(Self(generation(tx, Lock::Observe).await?))
    }

    pub async fn verify_before_commit(self, tx: &DatabaseTransaction) -> Result<(), DbErr> {
        if generation(tx, Lock::Shared).await? != self.0 {
            return Err(DbErr::Custom(
                "Flex field schema changed during owner write; retry the operation".into(),
            ));
        }
        Ok(())
    }
}
