//! Owner-scoped operator control for an Alloy cron dispatch without a terminal
//! receipt. Closing a claim acknowledges an accounted-for effect; it neither
//! invents a script execution outcome nor schedules a retry of the old slot.
use chrono::{DateTime, Utc};
use rustok_api::{AuthContext, Permission, has_effective_permission};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, Set, TransactionTrait, sea_query::Expr,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::durable::{cursor, has_terminal_log};

mod decision {
    use chrono::{DateTime, Utc};
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "alloy_cron_reviews")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub tenant_id: Uuid,
        #[sea_orm(primary_key, auto_increment = false)]
        pub execution_id: Uuid,
        pub script_id: Uuid,
        pub scheduled_at: DateTime<Utc>,
        pub source_revision: i32,
        pub actor_id: Uuid,
        pub evidence: String,
        pub closed_at: DateTime<Utc>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

#[derive(Clone, Debug, Serialize, async_graphql::SimpleObject)]
pub struct AlloyCronClaim {
    pub script_id: Uuid,
    pub execution_id: Uuid,
    pub scheduled_at: DateTime<Utc>,
    pub source_revision: i32,
    pub claimed_at: DateTime<Utc>,
    pub terminal_log_present: bool,
}

#[derive(Clone, Debug, Deserialize, async_graphql::InputObject)]
pub struct CloseAlloyCronClaim {
    pub script_id: Uuid,
    pub execution_id: Uuid,
    pub prior_worker_fenced: bool,
    pub evidence: String,
}

#[derive(Clone, Debug, Serialize, async_graphql::SimpleObject)]
pub struct AlloyCronReview {
    pub script_id: Uuid,
    pub execution_id: Uuid,
    pub scheduled_at: DateTime<Utc>,
    pub source_revision: i32,
    pub actor_id: Uuid,
    pub closed_at: DateTime<Utc>,
}

impl From<decision::Model> for AlloyCronReview {
    fn from(row: decision::Model) -> Self {
        Self {
            script_id: row.script_id,
            execution_id: row.execution_id,
            scheduled_at: row.scheduled_at,
            source_revision: row.source_revision,
            actor_id: row.actor_id,
            closed_at: row.closed_at,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AlloyCronReviewError {
    #[error("Alloy cron review requires a human scripts.manage principal")]
    Forbidden,
    #[error(
        "Alloy cron review requires exact claim identity, prior worker fencing and bounded evidence"
    )]
    Invalid,
    #[error("Alloy cron claim is no longer pending or the review does not match")]
    Conflict,
    #[error("Alloy cron review storage is unavailable")]
    Storage(#[source] sea_orm::DbErr),
}

impl From<sea_orm::DbErr> for AlloyCronReviewError {
    fn from(error: sea_orm::DbErr) -> Self {
        tracing::error!("Alloy cron review storage operation failed");
        Self::Storage(error)
    }
}

#[derive(Clone)]
pub struct AlloyCronControl {
    db: DatabaseConnection,
}

impl AlloyCronControl {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    fn authorize(auth: &AuthContext) -> Result<Uuid, AlloyCronReviewError> {
        if auth.tenant_id.is_nil()
            || !has_effective_permission(&auth.permissions, &Permission::SCRIPTS_MANAGE)
        {
            return Err(AlloyCronReviewError::Forbidden);
        }
        auth.human_user_id()
            .filter(|id| !id.is_nil())
            .ok_or(AlloyCronReviewError::Forbidden)
    }

    /// Pending includes live claims. A caller must independently fence the old
    /// worker and account for its effects before closing an interrupted claim.
    pub async fn pending(
        &self,
        auth: &AuthContext,
        after_script_id: Option<Uuid>,
        limit: u64,
    ) -> Result<Vec<AlloyCronClaim>, AlloyCronReviewError> {
        Self::authorize(auth)?;
        let mut query = cursor::Entity::find()
            .filter(cursor::Column::TenantId.eq(auth.tenant_id))
            .filter(cursor::Column::CompletedAt.is_null())
            .order_by_asc(cursor::Column::ScriptId)
            .limit(limit.clamp(1, 100));
        if let Some(after) = after_script_id {
            query = query.filter(cursor::Column::ScriptId.gt(after));
        }
        let mut claims = Vec::new();
        for row in query.all(&self.db).await? {
            let terminal_log_present =
                has_terminal_log(&self.db, row.tenant_id, row.script_id, row.execution_id).await?;
            claims.push(AlloyCronClaim {
                script_id: row.script_id,
                execution_id: row.execution_id,
                scheduled_at: row.scheduled_at,
                source_revision: row.source_revision,
                claimed_at: row.claimed_at,
                terminal_log_present,
            });
        }
        Ok(claims)
    }

    /// The exact cursor transition and immutable review commit together. A
    /// matching repeated request returns its original review, including after
    /// another occurrence has advanced the cursor. There is no requeue path.
    pub async fn close(
        &self,
        auth: &AuthContext,
        command: CloseAlloyCronClaim,
    ) -> Result<AlloyCronReview, AlloyCronReviewError> {
        let actor = Self::authorize(auth)?;
        let tenant = auth.tenant_id;
        let evidence = command.evidence.trim();
        if command.script_id.is_nil()
            || command.execution_id.is_nil()
            || !command.prior_worker_fenced
            || !(32..=2048).contains(&evidence.len())
            || evidence.contains('\0')
        {
            return Err(AlloyCronReviewError::Invalid);
        }

        let tx = self.db.begin().await?;
        let now = Utc::now();
        // Write first: take the cursor row's write lock before inspecting its
        // proof and prevent a new cron claim from advancing the reviewed row.
        let changed = cursor::Entity::update_many()
            .col_expr(cursor::Column::CompletedAt, Expr::value(now))
            .filter(cursor::Column::TenantId.eq(tenant))
            .filter(cursor::Column::ScriptId.eq(command.script_id))
            .filter(cursor::Column::ExecutionId.eq(command.execution_id))
            .filter(cursor::Column::CompletedAt.is_null())
            .exec(&tx)
            .await?
            .rows_affected;

        if changed != 1 {
            let existing = decision::Entity::find_by_id((tenant, command.execution_id))
                .one(&tx)
                .await?;
            tx.rollback().await?;
            return match existing {
                Some(row)
                    if row.script_id == command.script_id
                        && row.actor_id == actor
                        && row.evidence == evidence =>
                {
                    Ok(row.into())
                }
                _ => Err(AlloyCronReviewError::Conflict),
            };
        }

        let row = cursor::Entity::find_by_id((tenant, command.script_id))
            .filter(cursor::Column::ExecutionId.eq(command.execution_id))
            .one(&tx)
            .await?
            .ok_or(AlloyCronReviewError::Conflict)?;
        // A known terminal journal should be closed automatically, not
        // overwritten with a human decision. Leave it for the receipt sweep.
        if has_terminal_log(&tx, tenant, row.script_id, row.execution_id).await? {
            tx.rollback().await?;
            return Err(AlloyCronReviewError::Conflict);
        }
        let review = decision::ActiveModel {
            tenant_id: Set(tenant),
            execution_id: Set(row.execution_id),
            script_id: Set(row.script_id),
            scheduled_at: Set(row.scheduled_at),
            source_revision: Set(row.source_revision),
            actor_id: Set(actor),
            evidence: Set(evidence.to_owned()),
            closed_at: Set(now),
        }
        .insert(&tx)
        .await?;
        tx.commit().await?;
        Ok(review.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduler::durable::claim;
    use crate::{
        SeaOrmStorage,
        model::{RhaiWorkspace, Script, ScriptStatus, ScriptTrigger},
        storage::ScriptRegistry,
    };
    use chrono::Duration;
    use sea_orm::Database;
    use sea_orm_migration::SchemaManager;

    fn auth(tenant_id: Uuid) -> AuthContext {
        AuthContext {
            user_id: Uuid::new_v4(),
            tenant_id,
            session_id: Uuid::new_v4(),
            grant_type: "password".into(),
            client_id: None,
            scopes: vec![],
            permissions: vec![Permission::SCRIPTS_MANAGE],
        }
    }

    async fn fixture() -> (DatabaseConnection, Script, Uuid, DateTime<Utc>) {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for migration in crate::migrations::migrations() {
            migration.up(&SchemaManager::new(&db)).await.unwrap();
        }
        let mut script = Script::new(
            "cron review",
            RhaiWorkspace::single_source("40 + 2"),
            ScriptTrigger::Cron {
                expression: "* * * * * *".into(),
            },
        );
        script.tenant_id = Uuid::new_v4();
        script.status = ScriptStatus::Active;
        let script = SeaOrmStorage::new(db.clone()).save(script).await.unwrap();
        let slot = Utc::now();
        let execution = claim(&db, &script, slot, slot).await.unwrap().unwrap();
        (db, script, execution, slot)
    }

    fn command(script: Uuid, execution: Uuid) -> CloseAlloyCronClaim {
        CloseAlloyCronClaim {
            script_id: script,
            execution_id: execution,
            prior_worker_fenced: true,
            evidence: "Worker was stopped; the owner receipt was manually accounted for.".into(),
        }
    }

    #[tokio::test]
    async fn operator_review_is_tenant_bound_fenced_and_idempotent_without_replay() {
        let (db, script, execution, slot) = fixture().await;
        let control = AlloyCronControl::new(db.clone());
        let owner = auth(script.tenant_id);
        let other = auth(Uuid::new_v4());
        let cmd = command(script.id, execution);
        let mut service = owner.clone();
        service.grant_type = "client_credentials".into();
        let mut reader = owner.clone();
        reader.permissions.clear();
        for denied in [&service, &reader] {
            assert!(matches!(
                control.pending(denied, None, 50).await,
                Err(AlloyCronReviewError::Forbidden)
            ));
            assert!(matches!(
                control.close(denied, cmd.clone()).await,
                Err(AlloyCronReviewError::Forbidden)
            ));
        }
        assert!(control.pending(&other, None, 50).await.unwrap().is_empty());
        assert!(matches!(
            control.close(&other, cmd.clone()).await,
            Err(AlloyCronReviewError::Conflict)
        ));
        let claims = control.pending(&owner, None, 50).await.unwrap();
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].execution_id, execution);
        assert!(!claims[0].terminal_log_present);
        let mut unsafe_command = cmd.clone();
        unsafe_command.prior_worker_fenced = false;
        assert!(matches!(
            control.close(&owner, unsafe_command).await,
            Err(AlloyCronReviewError::Invalid)
        ));
        let mut wrong = cmd.clone();
        wrong.execution_id = Uuid::new_v4();
        assert!(matches!(
            control.close(&owner, wrong).await,
            Err(AlloyCronReviewError::Conflict)
        ));

        let receipt = control.close(&owner, cmd.clone()).await.unwrap();
        assert_eq!(receipt.actor_id, owner.user_id);
        assert_eq!(receipt.execution_id, execution);
        assert!(control.pending(&owner, None, 50).await.unwrap().is_empty());
        assert!(
            crate::execution_log::storage::Entity::find()
                .all(&db)
                .await
                .unwrap()
                .is_empty()
        );
        let later = slot + Duration::seconds(1);
        assert!(claim(&db, &script, slot, later).await.unwrap().is_none());
        let next = claim(&db, &script, later, later).await.unwrap().unwrap();
        assert_ne!(next, execution);
        let replay = control.close(&owner, cmd.clone()).await.unwrap();
        assert_eq!(replay.closed_at, receipt.closed_at);
        let mut changed = cmd;
        changed.evidence.push_str(" Changed evidence.");
        assert!(matches!(
            control.close(&owner, changed).await,
            Err(AlloyCronReviewError::Conflict)
        ));
        assert_eq!(decision::Entity::find().all(&db).await.unwrap().len(), 1);
        assert_eq!(
            control.pending(&owner, None, 50).await.unwrap()[0].execution_id,
            next
        );
        assert!(
            crate::migrations::migrations()
                .pop()
                .unwrap()
                .down(&SchemaManager::new(&db))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_terminal_execution_log_cannot_be_replaced_by_a_review() {
        let (db, script, execution, slot) = fixture().await;
        let control = AlloyCronControl::new(db.clone());
        let owner = auth(script.tenant_id);
        crate::execution_log::storage::ActiveModel {
            id: Set(execution),
            script_id: Set(script.id),
            script_name: Set(script.name.clone()),
            phase: Set("scheduled".into()),
            outcome: Set("success".into()),
            duration_ms: Set(1),
            user_id: Set(None),
            error: Set(None),
            tenant_id: Set(Some(script.tenant_id)),
            source_revision: Set(Some(script.version as i32)),
            source_digest: Set(None),
            policy_digest: Set(None),
            executor: Set(None),
            runtime_abi: Set(None),
            created_at: Set(slot),
        }
        .insert(&db)
        .await
        .unwrap();
        assert!(control.pending(&owner, None, 50).await.unwrap()[0].terminal_log_present);
        assert!(matches!(
            control.close(&owner, command(script.id, execution)).await,
            Err(AlloyCronReviewError::Conflict)
        ));
        assert!(decision::Entity::find().all(&db).await.unwrap().is_empty());
        assert!(claim(&db, &script, slot, slot).await.unwrap().is_none());
        assert!(control.pending(&owner, None, 50).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn graphql_cron_review_requires_only_owner_storage_not_a_live_sandbox() {
        use async_graphql::{EmptySubscription, Request, Schema};
        use rustok_api::TenantContext;
        let (db, script, execution, _) = fixture().await;
        let owner = auth(script.tenant_id);
        let schema = Schema::build(
            crate::graphql::AlloyQuery::default(),
            crate::graphql::AlloyMutation::default(),
            EmptySubscription,
        )
        .data(db)
        .data(owner)
        .data(TenantContext {
            id: script.tenant_id,
            name: "cron tenant".into(),
            slug: "cron-tenant".into(),
            domain: None,
            settings: serde_json::Value::Null,
            default_locale: "en".into(),
            is_active: true,
        })
        .finish();
        let query = schema
            .execute(Request::new(
                "{ alloyCronClaims { executionId terminalLogPresent } }",
            ))
            .await;
        assert!(query.errors.is_empty(), "{:?}", query.errors);
        assert_eq!(
            query.data.into_json().unwrap()["alloyCronClaims"][0]["executionId"],
            execution.to_string()
        );
        let mutation = schema.execute(Request::new(format!(
            "mutation {{ closeAlloyCronClaim(command: {{scriptId:\"{}\", executionId:\"{}\", priorWorkerFenced:true, evidence:\"Worker was stopped and owner receipt was independently reviewed.\"}}) {{ executionId }} }}",
            script.id, execution
        ))).await;
        assert!(mutation.errors.is_empty(), "{:?}", mutation.errors);
        assert_eq!(
            mutation.data.into_json().unwrap()["closeAlloyCronClaim"]["executionId"],
            execution.to_string()
        );
    }
}
