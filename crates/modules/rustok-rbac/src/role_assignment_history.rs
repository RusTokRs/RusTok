use sea_orm::{DatabaseTransaction, DbBackend, DbErr, Set, entity::prelude::*};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::role_mutation::{RbacRolePersistenceError, load_tenant_role_memberships_on};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct HistoricalRole {
    id: Uuid,
    slug: String,
}

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "rbac_role_assignment_history")]
struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    tenant_id: Uuid,
    #[sea_orm(primary_key, auto_increment = false)]
    durable_generation: i64,
    actor_id: Uuid,
    user_id: Uuid,
    occurred_at: DateTimeWithTimeZone,
    previous_roles: Json,
    assigned_role_id: Uuid,
    assigned_role_slug: String,
}

#[derive(Clone, Copy, Debug, EnumIter, DeriveRelation)]
enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

/// A before-image for one authorized replacement, bound to its caller-owned
/// transaction. Tenant, actor, user, and role fences must already be held.
/// This persistence primitive grants no authority and never commits.
pub struct RoleAssignmentHistoryCapture<'tx> {
    tx: &'tx DatabaseTransaction,
    tenant_id: Uuid,
    actor_id: Uuid,
    user_id: Uuid,
    before: Vec<HistoricalRole>,
}

impl<'tx> RoleAssignmentHistoryCapture<'tx> {
    pub async fn load_on(
        tx: &'tx DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        user_id: Uuid,
    ) -> Result<Self, RbacRolePersistenceError> {
        if [tenant_id, actor_id, user_id].iter().any(Uuid::is_nil) {
            return Err(DbErr::Custom("invalid RBAC assignment history identity".into()).into());
        }
        if tx.get_database_backend() == DbBackend::Postgres {
            tx.execute_unprepared(
                "LOCK TABLE rbac_role_assignment_history IN ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        let mut before = load_tenant_role_memberships_on(tx, tenant_id, user_id)
            .await?
            .into_iter()
            .map(|(id, slug)| HistoricalRole { id, slug })
            .collect::<Vec<_>>();
        before.sort_unstable_by_key(|role| role.id);
        Ok(Self {
            tx,
            tenant_id,
            actor_id,
            user_id,
            before,
        })
    }

    /// Read the actual membership after the write and append one record in
    /// the same transaction, before the outbox. A mismatched or unchanged
    /// assignment cannot settle as a historical change.
    pub async fn append(
        self,
        expected_role_id: Uuid,
        expected_role_slug: &str,
        generation: u64,
        occurred_at: DateTimeWithTimeZone,
    ) -> Result<(), RbacRolePersistenceError> {
        let settled =
            load_tenant_role_memberships_on(self.tx, self.tenant_id, self.user_id).await?;
        let [(role_id, role_slug)] = settled.as_slice() else {
            return Err(
                DbErr::Custom("RBAC role history requires one settled membership".into()).into(),
            );
        };
        if role_id.is_nil() || *role_id != expected_role_id || role_slug != expected_role_slug {
            return Err(DbErr::Custom("RBAC role history destination mismatch".into()).into());
        }
        if matches!(self.before.as_slice(), [previous] if previous.id == *role_id) {
            return Err(DbErr::Custom(
                "RBAC role history cannot record an unchanged membership".into(),
            )
            .into());
        }
        let durable_generation = i64::try_from(generation)
            .ok()
            .filter(|value| *value > 0)
            .ok_or_else(|| DbErr::Custom("invalid RBAC history generation".into()))?;
        let previous_roles = serde_json::to_value(&self.before)
            .map_err(|_| DbErr::Custom("RBAC role history serialization failed".into()))?;
        let expected = Model {
            tenant_id: self.tenant_id,
            durable_generation,
            actor_id: self.actor_id,
            user_id: self.user_id,
            occurred_at,
            previous_roles,
            assigned_role_id: *role_id,
            assigned_role_slug: role_slug.clone(),
        };
        Entity::insert(ActiveModel {
            tenant_id: Set(expected.tenant_id),
            durable_generation: Set(expected.durable_generation),
            actor_id: Set(expected.actor_id),
            user_id: Set(expected.user_id),
            occurred_at: Set(expected.occurred_at),
            previous_roles: Set(expected.previous_roles.clone()),
            assigned_role_id: Set(expected.assigned_role_id),
            assigned_role_slug: Set(expected.assigned_role_slug.clone()),
        })
        .exec_without_returning(self.tx)
        .await?;
        let recorded = Entity::find_by_id((expected.tenant_id, expected.durable_generation))
            .one(self.tx)
            .await?;
        if recorded.as_ref() != Some(&expected) {
            return Err(
                DbErr::Custom("RBAC role history append did not settle exactly".into()).into(),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, Statement, TransactionTrait};
    use sea_orm_migration::{MigrationTrait, SchemaManager};

    async fn execute(db: &impl ConnectionTrait, sql: &str, values: Vec<sea_orm::Value>) {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            sql,
            values,
        ))
        .await
        .unwrap();
    }

    async fn replace(tx: &DatabaseTransaction, user: Uuid, role: Uuid) {
        execute(
            tx,
            "DELETE FROM user_roles WHERE user_id = ?1",
            vec![user.into()],
        )
        .await;
        execute(
            tx,
            "INSERT INTO user_roles VALUES (?1, ?2)",
            vec![user.into(), role.into()],
        )
        .await;
    }

    #[tokio::test]
    async fn assignment_history_uses_exact_memberships_and_commits_atomically() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE tenants (id BLOB PRIMARY KEY);
             CREATE TABLE users (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL);
             CREATE TABLE roles (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, slug TEXT NOT NULL);
             CREATE TABLE user_roles (user_id BLOB NOT NULL, role_id BLOB NOT NULL);",
        )
        .await
        .unwrap();
        crate::m20261211_000001_create_role_assignment_history::Migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let [tenant, actor, target, custom, customer, next] =
            std::array::from_fn(|_| Uuid::new_v4());
        execute(&db, "INSERT INTO tenants VALUES (?1)", vec![tenant.into()]).await;
        execute(
            &db,
            "INSERT INTO users VALUES (?1, ?2)",
            vec![target.into(), tenant.into()],
        )
        .await;
        for (id, slug) in [
            (custom, "tenant-editor"),
            (customer, "customer"),
            (next, "tenant-auditor"),
        ] {
            execute(
                &db,
                "INSERT INTO roles VALUES (?1, ?2, ?3)",
                vec![id.into(), tenant.into(), slug.into()],
            )
            .await;
        }
        for id in [custom, customer] {
            execute(
                &db,
                "INSERT INTO user_roles VALUES (?1, ?2)",
                vec![target.into(), id.into()],
            )
            .await;
        }
        let now = chrono::Utc::now().fixed_offset();
        let tx = db.begin().await.unwrap();
        let before = RoleAssignmentHistoryCapture::load_on(&tx, tenant, actor, target)
            .await
            .unwrap();
        replace(&tx, target, next).await;
        before.append(next, "tenant-auditor", 7, now).await.unwrap();
        tx.rollback().await.unwrap(); // A later command error must roll back both.
        assert!(
            Entity::find_by_id((tenant, 7))
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            load_tenant_role_memberships_on(&db, tenant, target)
                .await
                .unwrap()
                .len(),
            2
        );

        let tx = db.begin().await.unwrap();
        let before = RoleAssignmentHistoryCapture::load_on(&tx, tenant, actor, target)
            .await
            .unwrap();
        replace(&tx, target, next).await;
        before.append(next, "tenant-auditor", 7, now).await.unwrap();
        tx.commit().await.unwrap();
        let recorded = Entity::find_by_id((tenant, 7))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let mut expected = vec![
            HistoricalRole {
                id: custom,
                slug: "tenant-editor".into(),
            },
            HistoricalRole {
                id: customer,
                slug: "customer".into(),
            },
        ];
        expected.sort_unstable_by_key(|role| role.id);
        assert_eq!(
            serde_json::from_value::<Vec<HistoricalRole>>(recorded.previous_roles).unwrap(),
            expected
        );
        assert_eq!(
            (
                recorded.actor_id,
                recorded.user_id,
                recorded.assigned_role_id,
                recorded.assigned_role_slug.as_str(),
                recorded.occurred_at
            ),
            (actor, target, next, "tenant-auditor", now),
        );

        // An unchanged set and a suppressed append are not successful writes.
        let tx = db.begin().await.unwrap();
        let unchanged = RoleAssignmentHistoryCapture::load_on(&tx, tenant, actor, target)
            .await
            .unwrap();
        assert!(
            unchanged
                .append(next, "tenant-auditor", 8, now)
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();

        db.execute_unprepared(
            "CREATE TRIGGER ignore_history BEFORE INSERT ON rbac_role_assignment_history
             BEGIN SELECT RAISE(IGNORE); END;",
        )
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        let before = RoleAssignmentHistoryCapture::load_on(&tx, tenant, actor, target)
            .await
            .unwrap();
        replace(&tx, target, custom).await;
        assert!(
            before
                .append(custom, "tenant-editor", 8, now)
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        assert_eq!(
            load_tenant_role_memberships_on(&db, tenant, target)
                .await
                .unwrap(),
            vec![(next, "tenant-auditor".into())]
        );

        // Role edits/deletion don't reinterpret the recorded identifiers.
        execute(&db, "DELETE FROM roles WHERE id = ?1", vec![custom.into()]).await;
        assert!(
            Entity::find_by_id((tenant, 7))
                .one(&db)
                .await
                .unwrap()
                .is_some()
        );
        execute(
            &db,
            "DELETE FROM tenants WHERE id = ?1",
            vec![tenant.into()],
        )
        .await;
        assert!(
            Entity::find_by_id((tenant, 7))
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );
    }
}
