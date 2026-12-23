use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        use WorkflowContinuations::*;
        manager
            .create_table(
                sea_orm_migration::prelude::Table::create()
                    .table(Table)
                    .col(ColumnDef::new(ExecutionId).uuid().not_null().primary_key())
                    .col(ColumnDef::new(TenantId).uuid().not_null())
                    .col(ColumnDef::new(Plan).json_binary().not_null())
                    .col(ColumnDef::new(Progress).json_binary().not_null())
                    .col(ColumnDef::new(Active).boolean().not_null())
                    .col(ColumnDef::new(Generation).big_integer().not_null())
                    .col(ColumnDef::new(DueAt).timestamp_with_time_zone())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_workflow_continuations_execution")
                            .from(Table, ExecutionId)
                            .to(WorkflowExecutions::Table, WorkflowExecutions::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        for (name, columns) in [
            ("idx_workflow_continuations_due", [DueAt, TenantId]),
            ("idx_workflow_continuations_tenant_due", [TenantId, DueAt]),
        ] {
            let mut index = Index::create();
            index.name(name).table(Table);
            for column in columns {
                index.col(column);
            }
            manager.create_index(index.to_owned()).await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Dropping a live cursor would orphan an execution whose pinned plan
        // is the only safe way to continue it.
        // An inactive cursor can still own an unresolved external effect
        // or the only copy of a human review. Both must survive a downgrade.
        let query = Query::select()
            .column(WorkflowContinuations::ExecutionId)
            .from(WorkflowContinuations::Table)
            .and_where(
                Expr::col(WorkflowContinuations::Active)
                    .eq(true)
                    .or(Expr::cust("progress -> 'review' IS NOT NULL"))
                    .or(Expr::col(WorkflowContinuations::ExecutionId).in_subquery(
                        Query::select()
                            .column(WorkflowExecutions::Id)
                            .from(WorkflowExecutions::Table)
                            .and_where(
                                Expr::col(WorkflowExecutions::Status).eq("reconciliation_required"),
                            )
                            .to_owned(),
                    )),
            )
            .limit(1)
            .to_owned();
        if manager.get_connection().query_one(&query).await?.is_some() {
            return Err(DbErr::Custom(
                "Drain Workflow continuations and retain review records before rollback".into(),
            ));
        }
        manager
            .drop_table(Table::drop().table(WorkflowContinuations::Table).to_owned())
            .await
    }
}

#[derive(DeriveIden)]
enum WorkflowContinuations {
    Table,
    ExecutionId,
    TenantId,
    Plan,
    Progress,
    Active,
    Generation,
    DueAt,
}

#[derive(DeriveIden)]
enum WorkflowExecutions {
    Table,
    Id,
    Status,
}
