//! Evidence-bearing terminal reconciliation, never manual replay.
use super::m20261213_000002_guard_auth_recovery_email_attempts as previous;
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

#[derive(DeriveMigrationName)]
pub struct Migration;

const COLUMNS: &[(&str, &str)] = &[
    ("reconciled_at", "BIGINT"),
    ("reconciliation_operator_id", "UUID"),
    ("reconciliation_evidence_id", "UUID"),
    ("reconciliation_decision", "VARCHAR(32)"),
];

fn empty(prefix: &str) -> String {
    COLUMNS
        .iter()
        .map(|(name, _)| format!("{prefix}.{name} IS NULL"))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn transition(backend: DatabaseBackend) -> String {
    let nil = |field: &str| {
        let base = format!(
            "NEW.{field} IS NOT NULL AND NEW.{field} <> '00000000-0000-0000-0000-000000000000'"
        );
        if backend == DatabaseBackend::Sqlite {
            format!("{base} AND NEW.{field} <> X'00000000000000000000000000000000'")
        } else {
            base
        }
    };
    let clock_type = if backend == DatabaseBackend::Sqlite {
        "AND typeof(NEW.reconciled_at) = 'integer'"
    } else {
        ""
    };
    format!(
        r#"
        ({old_empty}) AND (
            (({ordinary}) AND ({new_empty}))
            OR (
                OLD.status = 'reconciliation_required'
                AND NEW.attempt = OLD.attempt
                AND NEW.attempt_started_at = OLD.attempt_started_at
                AND NEW.settled_at = OLD.settled_at
                AND NEW.next_attempt_at IS NULL
                AND NEW.reconciled_at >= OLD.settled_at
                {clock_type}
                AND ({operator})
                AND ({evidence})
                AND (
                    (NEW.reconciliation_decision = 'smtp_accepted' AND NEW.status = 'accepted')
                    OR (NEW.reconciliation_decision = 'smtp_not_accepted' AND NEW.status = 'terminal_refusal'
                        AND NEW.reconciled_at >= OLD.expires_at)
                )
            )
        )
    "#,
        old_empty = empty("OLD"),
        new_empty = empty("NEW"),
        ordinary = previous::TRANSITION,
        operator = nil("reconciliation_operator_id"),
        evidence = nil("reconciliation_evidence_id")
    )
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        if !matches!(backend, DatabaseBackend::Postgres | DatabaseBackend::Sqlite) {
            return Err(DbErr::Custom(
                "unsupported recovery email reconciliation backend".into(),
            ));
        }
        for (name, kind) in COLUMNS {
            db.execute_unprepared(&format!(
                "ALTER TABLE auth_recovery_email_intents ADD COLUMN {name} {kind}"
            ))
            .await?;
        }
        let predicate = transition(backend);
        let empty_new = empty("NEW");
        match backend {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(&format!(r#"
CREATE OR REPLACE FUNCTION auth_guard_recovery_email_attempts() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'Auth recovery email evidence cannot be truncated' USING ERRCODE = '23514';
    ELSIF TG_OP = 'DELETE' THEN
        IF OLD.status NOT IN ('accepted', 'cancelled', 'terminal_refusal') THEN
            RAISE EXCEPTION 'Auth recovery email unresolved evidence cannot be deleted' USING ERRCODE = '23514';
        END IF;
        RETURN OLD;
    ELSIF TG_OP = 'INSERT' THEN
        IF NEW.status <> 'pending' OR NEW.attempt <> 0 OR NOT ({empty_new}) THEN
            RAISE EXCEPTION 'Auth recovery email intent must begin pending' USING ERRCODE = '23514';
        END IF;
    ELSIF TG_OP = 'UPDATE' THEN
        IF NOT COALESCE(({predicate}), FALSE) THEN
            RAISE EXCEPTION 'Auth recovery email attempt transition denied' USING ERRCODE = '23514';
        END IF;
    END IF;
    RETURN NEW;
END; $$;
"#)).await?;
            }
            DatabaseBackend::Sqlite => {
                db.execute_unprepared("DROP TRIGGER auth_recovery_email_attempt_update_guard")
                    .await?;
                db.execute_unprepared(&format!(
                    r#"
CREATE TRIGGER auth_recovery_email_attempt_update_guard
BEFORE UPDATE ON auth_recovery_email_intents
WHEN NOT COALESCE(({predicate}), 0)
BEGIN SELECT RAISE(ABORT, 'Auth recovery email attempt transition denied'); END
"#
                ))
                .await?;
                db.execute_unprepared(&format!(
                    r#"
CREATE TRIGGER auth_recovery_email_reconciliation_insert_guard
BEFORE INSERT ON auth_recovery_email_intents
WHEN NOT ({empty_new})
BEGIN SELECT RAISE(ABORT, 'Auth recovery email reconciliation cannot be inserted'); END
"#
                ))
                .await?;
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        if db
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM auth_recovery_email_intents LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Custom(
                "recovery email reconciliation rollback requires an empty ledger".into(),
            ));
        }
        if backend == DatabaseBackend::Sqlite {
            db.execute_unprepared("DROP TRIGGER auth_recovery_email_reconciliation_insert_guard")
                .await?;
        }
        previous::Migration.down(manager).await?;
        for (name, _) in COLUMNS.iter().rev() {
            db.execute_unprepared(&format!(
                "ALTER TABLE auth_recovery_email_intents DROP COLUMN {name}"
            ))
            .await?;
        }
        previous::Migration.up(manager).await?;
        Ok(())
    }
}
