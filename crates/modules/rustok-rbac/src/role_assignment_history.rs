use sea_orm::{DatabaseTransaction, DbBackend, DbErr, Set, entity::prelude::*};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::role_mutation::{RbacRolePersistenceError, load_tenant_role_memberships_on};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "graphql", derive(async_graphql::SimpleObject))]
pub struct HistoricalRole {
    pub id: Uuid,
    pub slug: String,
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

#[cfg(feature = "graphql")]
mod read {
    use super::{Column, Entity, HistoricalRole, Model};
    use rustok_api::graphql::{decode_cursor, encode_cursor};
    use sea_orm::{
        ColumnTrait, ConnectionTrait, DbErr, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    };
    use uuid::Uuid;

    pub const ROLE_ASSIGNMENT_HISTORY_PAGE_SIZE: u64 = 20;

    #[derive(async_graphql::SimpleObject)]
    pub struct RoleAssignmentHistoryEntry {
        pub cursor: String,
        pub actor_id: Uuid,
        pub user_id: Uuid,
        pub occurred_at: chrono::DateTime<chrono::Utc>,
        pub previous_roles: Vec<HistoricalRole>,
        pub assigned_role: HistoricalRole,
    }

    #[derive(async_graphql::SimpleObject)]
    pub struct RoleAssignmentHistoryPage {
        pub items: Vec<RoleAssignmentHistoryEntry>,
        pub next_after: Option<String>,
    }

    #[derive(Debug, thiserror::Error)]
    pub enum RoleAssignmentHistoryReadError {
        #[error("Invalid role assignment history cursor")]
        InvalidCursor,
        #[error(transparent)]
        Storage(#[from] DbErr),
    }

    fn cursor(tenant_id: Uuid, generation: i64) -> String {
        format!("{tenant_id}.{}", encode_cursor(generation))
    }

    fn parse_after(tenant_id: Uuid, after: &str) -> Result<i64, RoleAssignmentHistoryReadError> {
        // UUID + separator + at most 28 base64 bytes for a positive i64.
        if after.len() > 65 {
            return Err(RoleAssignmentHistoryReadError::InvalidCursor);
        }
        let (tenant, value) = after
            .split_once('.')
            .ok_or(RoleAssignmentHistoryReadError::InvalidCursor)?;
        if tenant != tenant_id.to_string() {
            return Err(RoleAssignmentHistoryReadError::InvalidCursor);
        }
        decode_cursor(value)
            .filter(|position| *position > 0 && encode_cursor(*position) == value)
            .ok_or(RoleAssignmentHistoryReadError::InvalidCursor)
    }

    impl TryFrom<Model> for RoleAssignmentHistoryEntry {
        type Error = DbErr;

        fn try_from(row: Model) -> Result<Self, Self::Error> {
            let corrupt = || DbErr::Custom("Invalid persisted role assignment history".into());
            let previous_roles: Vec<HistoricalRole> =
                serde_json::from_value(row.previous_roles).map_err(|_| corrupt())?;
            if row.durable_generation <= 0
                || [row.actor_id, row.user_id, row.assigned_role_id]
                    .iter()
                    .any(Uuid::is_nil)
                || row.assigned_role_slug.is_empty()
                || previous_roles
                    .iter()
                    .any(|role| role.id.is_nil() || role.slug.is_empty())
                || previous_roles
                    .windows(2)
                    .any(|pair| pair[0].id >= pair[1].id)
            {
                return Err(corrupt());
            }
            Ok(Self {
                cursor: cursor(row.tenant_id, row.durable_generation),
                actor_id: row.actor_id,
                user_id: row.user_id,
                occurred_at: row.occurred_at.to_utc(),
                previous_roles,
                assigned_role: HistoricalRole {
                    id: row.assigned_role_id,
                    slug: row.assigned_role_slug,
                },
            })
        }
    }

    /// Owner storage read. The host must admit live direct-session access first.
    pub async fn read_role_assignment_history_on(
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
        after: Option<&str>,
    ) -> Result<RoleAssignmentHistoryPage, RoleAssignmentHistoryReadError> {
        if tenant_id.is_nil() {
            return Err(RoleAssignmentHistoryReadError::InvalidCursor);
        }
        let mut query = Entity::find().filter(Column::TenantId.eq(tenant_id));
        if let Some(after) = after {
            query = query.filter(Column::DurableGeneration.lt(parse_after(tenant_id, after)?));
        }
        let mut rows = query
            .order_by_desc(Column::DurableGeneration)
            .limit(ROLE_ASSIGNMENT_HISTORY_PAGE_SIZE + 1)
            .all(db)
            .await?;
        let limit = ROLE_ASSIGNMENT_HISTORY_PAGE_SIZE as usize;
        let has_more = rows.len() > limit;
        rows.truncate(limit);
        let items = rows
            .into_iter()
            .map(RoleAssignmentHistoryEntry::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        let next_after = if has_more {
            items.last().map(|entry| entry.cursor.clone())
        } else {
            None
        };
        Ok(RoleAssignmentHistoryPage { items, next_after })
    }

    #[cfg(test)]
    #[test]
    fn history_cursor_rejects_cross_tenant_or_invalid_positions() {
        let tenant = Uuid::new_v4();
        let encoded = cursor(tenant, i64::MAX);
        assert_eq!(parse_after(tenant, &encoded).unwrap(), i64::MAX);
        assert!(parse_after(Uuid::new_v4(), &encoded).is_err());
        assert!(parse_after(tenant, &cursor(tenant, 0)).is_err());
        assert!(parse_after(tenant, &format!("{tenant}.42")).is_err());
    }
}

#[cfg(feature = "graphql")]
pub use read::{
    RoleAssignmentHistoryEntry, RoleAssignmentHistoryPage, RoleAssignmentHistoryReadError,
    read_role_assignment_history_on,
};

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

    #[cfg(feature = "graphql")]
    #[tokio::test]
    async fn history_pages_do_not_cross_tenants_or_repeat_rows() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE tenants (id BLOB PRIMARY KEY)")
            .await
            .unwrap();
        crate::m20261211_000001_create_role_assignment_history::Migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let [tenant, foreign, actor, foreign_actor, user, role] =
            std::array::from_fn(|_| Uuid::new_v4());
        for (tenant, actor) in [(tenant, actor), (foreign, foreign_actor)] {
            execute(&db, "INSERT INTO tenants VALUES (?1)", vec![tenant.into()]).await;
            for generation in 1..=21 {
                Entity::insert(ActiveModel {
                    tenant_id: Set(tenant),
                    durable_generation: Set(generation),
                    actor_id: Set(actor),
                    user_id: Set(user),
                    occurred_at: Set(chrono::Utc::now().fixed_offset()),
                    previous_roles: Set(serde_json::json!([])),
                    assigned_role_id: Set(role),
                    assigned_role_slug: Set("tenant-editor".into()),
                })
                .exec_without_returning(&db)
                .await
                .unwrap();
            }
        }
        let page = read_role_assignment_history_on(&db, tenant, None)
            .await
            .unwrap();
        assert_eq!(page.items.len(), 20);
        assert!(page.items.iter().all(|entry| entry.actor_id == actor));
        let after = page.next_after.as_deref().unwrap();
        assert_eq!(page.items.last().unwrap().cursor, after);
        let rest = read_role_assignment_history_on(&db, tenant, Some(after))
            .await
            .unwrap();
        assert_eq!(rest.items.len(), 1);
        assert_eq!(rest.items[0].actor_id, actor);
        assert!(
            !page
                .items
                .iter()
                .any(|entry| entry.cursor == rest.items[0].cursor)
        );
        assert!(rest.next_after.is_none());
        assert!(matches!(
            read_role_assignment_history_on(&db, foreign, Some(after)).await,
            Err(RoleAssignmentHistoryReadError::InvalidCursor)
        ));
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
