use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

pub(crate) const NAME: &str = "m20261211_000001_create_role_assignment_history";

// Tenant retirement follows the existing RBAC cascade admission contract.
// Ordinary appenders already hold the tenant admission lock.
const POSTGRES_TENANT_FENCE: &str = r#"
CREATE FUNCTION rbac_fence_role_assignment_history_cascade() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    LOCK TABLE rbac_role_assignment_history IN ROW EXCLUSIVE MODE NOWAIT;
    IF row_security_active('rbac_role_assignment_history'::regclass) THEN
        RAISE EXCEPTION 'RBAC role assignment history cascade visibility incomplete' USING ERRCODE = '42501';
    END IF;
    PERFORM 1 FROM rbac_role_assignment_history WHERE tenant_id = OLD.id
        ORDER BY durable_generation FOR UPDATE NOWAIT;
    RETURN OLD;
END; $$;

CREATE TRIGGER rbac_tenant_role_assignment_history_fence BEFORE DELETE ON tenants
FOR EACH ROW EXECUTE FUNCTION rbac_fence_role_assignment_history_cascade();
"#;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = manager.get_database_backend();
        if !matches!(backend, DatabaseBackend::Postgres | DatabaseBackend::Sqlite) {
            return Err(DbErr::Migration(
                "unsupported RBAC role history database".into(),
            ));
        }
        manager
            .create_table(
                Table::create()
                    .table(Alias::new("rbac_role_assignment_history"))
                    .col(ColumnDef::new(Alias::new("tenant_id")).uuid().not_null())
                    .col(
                        ColumnDef::new(Alias::new("durable_generation"))
                            .big_integer()
                            .not_null(),
                    )
                    .col(ColumnDef::new(Alias::new("actor_id")).uuid().not_null())
                    .col(ColumnDef::new(Alias::new("user_id")).uuid().not_null())
                    .col(
                        ColumnDef::new(Alias::new("occurred_at"))
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(Alias::new("previous_roles"))
                            .json_binary()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(Alias::new("assigned_role_id"))
                            .uuid()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(Alias::new("assigned_role_slug"))
                            .string_len(64)
                            .not_null(),
                    )
                    .primary_key(
                        Index::create()
                            .col(Alias::new("tenant_id"))
                            .col(Alias::new("durable_generation")),
                    )
                    .check(Expr::cust(
                        "durable_generation > 0 AND length(assigned_role_slug) > 0",
                    ))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rbac_role_assignment_history_tenant")
                            .from(
                                Alias::new("rbac_role_assignment_history"),
                                Alias::new("tenant_id"),
                            )
                            .to(Alias::new("tenants"), Alias::new("id"))
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        if backend == DatabaseBackend::Postgres {
            manager
                .get_connection()
                .execute_unprepared(POSTGRES_TENANT_FENCE)
                .await?;
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "RBAC assignment history cannot be dropped by a schema rollback".into(),
        ))
    }
}
