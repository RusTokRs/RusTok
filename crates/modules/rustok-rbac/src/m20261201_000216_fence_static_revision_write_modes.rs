//! Reserve revision-owner table write modes before static RBAC relation changes.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE OR REPLACE FUNCTION rbac_fence_membership_parents() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    subject_ids uuid[];
    role_ids uuid[];
BEGIN
    -- Hold table visibility stable before inspecting parent RLS. Do not
    -- wait for conflicting DDL while already holding a child row.
    -- The AFTER trigger updates users.rbac_membership_revision. Reserve
    -- the UPDATE table mode now; ROW SHARE alone permits a SHARE holder
    -- that would make the later UPDATE wait while holding relation rows.
    LOCK TABLE users IN ROW EXCLUSIVE MODE NOWAIT;
    LOCK TABLE roles IN ROW SHARE MODE NOWAIT;
    -- The revision writer must see every surviving subject, including cascades.
    IF row_security_active('users'::regclass) OR row_security_active('roles'::regclass) THEN
        RAISE EXCEPTION 'RBAC membership parent visibility is incomplete' USING ERRCODE = '42501';
    END IF;
    IF TG_OP = 'INSERT' THEN
        subject_ids := ARRAY[NEW.user_id];
        role_ids := ARRAY[NEW.role_id];
    ELSIF TG_OP = 'UPDATE' THEN
        IF NEW.id IS DISTINCT FROM OLD.id THEN
            RAISE EXCEPTION 'RBAC membership ID is immutable' USING ERRCODE = '23514';
        END IF;
        subject_ids := ARRAY[OLD.user_id, NEW.user_id];
        role_ids := ARRAY[OLD.role_id, NEW.role_id];
    ELSE
        subject_ids := ARRAY[OLD.user_id];
        -- DELETE requires no new role FK lock. The role or user may already
        -- be gone in an ON DELETE CASCADE from this transaction.
        role_ids := ARRAY[]::uuid[];
    END IF;

    -- UPDATE/DELETE may already own the relation row. Never wait for a
    -- parent here. NO KEY UPDATE is sufficient for the revision increment;
    -- SHARE protects a referenced role's non-key tenant changes as well.
    PERFORM 1 FROM users WHERE id = ANY(subject_ids)
        ORDER BY id FOR NO KEY UPDATE NOWAIT;
    PERFORM 1 FROM roles WHERE id = ANY(role_ids)
        ORDER BY id FOR SHARE NOWAIT;
    -- Existing tenant-integrity BEFORE triggers run after this guard
    -- (trigger names sort lexically); they validate the locked NEW parents.
    IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
EXCEPTION WHEN lock_not_available THEN
    RAISE EXCEPTION 'RBAC membership parent fence busy' USING ERRCODE = '55P03';
END; $$;

CREATE OR REPLACE FUNCTION rbac_fence_grant_parents() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    role_ids uuid[];
    permission_ids uuid[];
BEGIN
    -- The AFTER trigger updates roles.grant_revision. Permission parents
    -- are read-only here and retain the weaker FK protection mode.
    LOCK TABLE roles IN ROW EXCLUSIVE MODE NOWAIT;
    LOCK TABLE permissions IN ROW SHARE MODE NOWAIT;
    IF row_security_active('roles'::regclass) OR row_security_active('permissions'::regclass) THEN
        RAISE EXCEPTION 'RBAC grant parent visibility is incomplete' USING ERRCODE = '42501';
    END IF;
    IF TG_OP = 'INSERT' THEN
        role_ids := ARRAY[NEW.role_id];
        permission_ids := ARRAY[NEW.permission_id];
    ELSIF TG_OP = 'UPDATE' THEN
        IF NEW.id IS DISTINCT FROM OLD.id THEN
            RAISE EXCEPTION 'RBAC grant ID is immutable' USING ERRCODE = '23514';
        END IF;
        role_ids := ARRAY[OLD.role_id, NEW.role_id];
        permission_ids := ARRAY[OLD.permission_id, NEW.permission_id];
    ELSE
        role_ids := ARRAY[OLD.role_id];
        permission_ids := ARRAY[]::uuid[];
    END IF;

    PERFORM 1 FROM roles WHERE id = ANY(role_ids)
        ORDER BY id FOR NO KEY UPDATE NOWAIT;
    PERFORM 1 FROM permissions WHERE id = ANY(permission_ids)
        ORDER BY id FOR SHARE NOWAIT;
    IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
EXCEPTION WHEN lock_not_available THEN
    RAISE EXCEPTION 'RBAC grant parent fence busy' USING ERRCODE = '55P03';
END; $$;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                let db = manager.get_connection();
                // Drain relation writers before replacing the existing guards.
                // A busy cutover must be retried after quiescing writers.
                db.execute_unprepared(
                    "LOCK TABLE user_roles, role_permissions IN SHARE ROW EXCLUSIVE MODE NOWAIT",
                )
                .await?;
                db.execute_unprepared(POSTGRES).await?;
                Ok(())
            }
            // SQLite already serializes writes.
            DatabaseBackend::Sqlite => Ok(()),
            _ => Err(DbErr::Migration(
                "unsupported RBAC revision fence backend".into(),
            )),
        }
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "RBAC revision write fences cannot be downgraded safely".into(),
        ))
    }
}
