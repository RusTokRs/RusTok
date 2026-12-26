use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use futures_util::TryStreamExt;
use sea_orm::entity::prelude::DateTimeWithTimeZone;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, DbErr, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect, Statement, StreamTrait,
};
use uuid::Uuid;

use crate::models::_entities::users::{Column as UsersColumn, Entity as UsersEntity};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DashboardUserStatsSnapshot {
    pub total_count: i64,
    pub current_count: i64,
    pub previous_count: i64,
}

#[derive(Debug, Clone)]
pub struct DashboardActivityUser {
    pub id: Uuid,
    pub email: String,
    pub name: Option<String>,
    pub created_at: DateTimeWithTimeZone,
}

pub async fn load_user_stats_snapshot<C>(
    db: &C,
    tenant_id: Uuid,
    current_period_start: DateTime<Utc>,
    previous_period_start: DateTime<Utc>,
) -> Result<DashboardUserStatsSnapshot, DbErr>
where
    C: ConnectionTrait + StreamTrait,
{
    if tenant_id.is_nil() || current_period_start < previous_period_start {
        return Err(DbErr::Custom(
            "invalid user dashboard statistics scope or periods".into(),
        ));
    }
    let backend = ConnectionTrait::get_database_backend(db);
    if backend == DbBackend::Sqlite {
        // SQLite compares stored timestamp strings lexically, not by instant.
        // Stream only the owner-scoped timestamps and compare decoded values
        // without losing precision at a period boundary.
        let rows = db
            .stream_raw(Statement::from_sql_and_values(
                backend,
                "SELECT created_at FROM users WHERE tenant_id = ?1",
                [tenant_id.into()],
            ))
            .await?;
        let mut rows = std::pin::pin!(rows);
        let mut snapshot = DashboardUserStatsSnapshot::default();
        while let Some(row) = rows.try_next().await? {
            let created_at: DateTimeWithTimeZone = row.try_get("", "created_at")?;
            snapshot.total_count += 1;
            if created_at >= current_period_start {
                snapshot.current_count += 1;
            } else if created_at >= previous_period_start {
                snapshot.previous_count += 1;
            }
        }
        return Ok(snapshot);
    }
    if backend != DbBackend::Postgres {
        return Err(DbErr::Custom(format!(
            "user dashboard statistics do not support {backend:?}"
        )));
    }

    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            r#"
            SELECT
                COUNT(*) AS total_count,
                COUNT(*) FILTER (WHERE created_at >= $2) AS current_count,
                COUNT(*) FILTER (WHERE created_at >= $3 AND created_at < $2) AS previous_count
            FROM users WHERE tenant_id = $1
            "#,
            [
                tenant_id.into(),
                current_period_start.into(),
                previous_period_start.into(),
            ],
        ))
        .await?
        .ok_or_else(|| DbErr::Custom("user dashboard aggregate did not return a row".into()))?;

    Ok(DashboardUserStatsSnapshot {
        total_count: row.try_get("", "total_count")?,
        current_count: row.try_get("", "current_count")?,
        previous_count: row.try_get("", "previous_count")?,
    })
}

pub async fn load_recent_user_activity(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    limit: u64,
) -> Result<Vec<DashboardActivityUser>, DbErr> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    if ConnectionTrait::get_database_backend(db) == DbBackend::Sqlite {
        return load_sqlite_recent_user_activity(db, tenant_id, limit).await;
    }

    let users = recent_user_activity_query(tenant_id, limit).all(db).await?;

    Ok(users
        .into_iter()
        .map(|user| DashboardActivityUser {
            id: user.id,
            email: user.email,
            name: user.name,
            created_at: user.created_at,
        })
        .collect())
}

async fn load_sqlite_recent_user_activity(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    limit: u64,
) -> Result<Vec<DashboardActivityUser>, DbErr> {
    let rows = db
        .stream_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT id, email, name, created_at FROM users WHERE tenant_id = ?1",
            [tenant_id.into()],
        ))
        .await?;
    let mut rows = std::pin::pin!(rows);
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    // Keep only the newest limit rows. The timestamp comparison is chronological
    // even with different offsets; the immutable ID breaks exact-time ties.
    let mut newest = BTreeMap::new();
    while let Some(row) = rows.try_next().await? {
        let id = row.try_get("", "id")?;
        let created_at = row.try_get("", "created_at")?;
        newest.insert(
            (created_at, id),
            DashboardActivityUser {
                id,
                email: row.try_get("", "email")?,
                name: row.try_get("", "name")?,
                created_at,
            },
        );
        if newest.len() > limit {
            let _ = newest.pop_first();
        }
    }
    Ok(newest.into_values().rev().collect())
}

fn recent_user_activity_query(tenant_id: Uuid, limit: u64) -> sea_orm::Select<UsersEntity> {
    UsersEntity::find()
        .filter(UsersColumn::TenantId.eq(tenant_id))
        .order_by_desc(UsersColumn::CreatedAt)
        .order_by_desc(UsersColumn::Id)
        .limit(limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::QueryTrait;

    #[test]
    fn postgres_recent_activity_uses_a_unique_tie_breaker() {
        let sql = recent_user_activity_query(Uuid::new_v4(), 8)
            .build(DbBackend::Postgres)
            .to_string();
        let order = sql.split("ORDER BY").nth(1).expect("activity ordering");
        assert!(order.contains("\"created_at\" DESC"), "{sql}");
        assert!(order.contains("\"id\" DESC"), "{sql}");
        assert!(order.find("created_at") < order.find("\"id\""), "{sql}");
    }

    #[tokio::test]
    async fn dashboard_snapshot_does_not_mix_cross_owner_commits() {
        use crate::services::read_snapshot::begin_read_snapshot;
        use sea_orm::{ConnectOptions, Database, TransactionTrait};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dashboard.sqlite");
        let mut options = ConnectOptions::new(format!("sqlite://{}?mode=rwc", path.display()));
        options.max_connections(1);
        let writer = Database::connect(options.clone()).await.unwrap();
        writer
            .execute_unprepared("PRAGMA journal_mode = WAL")
            .await
            .unwrap();
        for table in ["users", "blog_posts"] {
            writer
                .execute_unprepared(&format!(
                    "CREATE TABLE {table} (tenant_id BLOB NOT NULL, created_at TEXT NOT NULL)"
                ))
                .await
                .unwrap();
        }
        let reader = Database::connect(options).await.unwrap();
        let tenant = Uuid::from_u128(10);
        let current = "2026-01-02T00:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let previous = "2026-01-01T00:00:00Z".parse::<DateTime<Utc>>().unwrap();

        // The lean CI profile does not mount Blog. Still exercise a second
        // owner's query on the same connection in that profile.
        async fn post_count(
            db: &impl ConnectionTrait,
            tenant: Uuid,
            current: DateTime<Utc>,
            previous: DateTime<Utc>,
        ) -> i64 {
            #[cfg(feature = "mod-blog")]
            {
                rustok_blog::load_blog_post_stats_snapshot(
                    db,
                    rustok_api::StorageScope::try_from(tenant).unwrap(),
                    current,
                    previous,
                )
                .await
                .unwrap()
                .total_count
            }
            #[cfg(not(feature = "mod-blog"))]
            {
                let _ = (current, previous);
                db.query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "SELECT COUNT(*) AS total_count FROM blog_posts WHERE tenant_id = ?1",
                    [tenant.into()],
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get("", "total_count")
                .unwrap()
            }
        }

        let snapshot = begin_read_snapshot(&reader).await.unwrap();
        assert_eq!(
            load_user_stats_snapshot(&snapshot, tenant, current, previous)
                .await
                .unwrap()
                .total_count,
            0
        );

        // A separate writer commits both owner mutations together while the
        // report is open. An autocommit read would expose the new post next
        // to the old user count, a state that was never committed.
        let mutation = writer.begin().await.unwrap();
        for table in ["users", "blog_posts"] {
            mutation
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    format!("INSERT INTO {table} (tenant_id, created_at) VALUES (?1, ?2)"),
                    [tenant.into(), current.into()],
                ))
                .await
                .unwrap();
        }
        mutation.commit().await.unwrap();
        assert_eq!(post_count(&snapshot, tenant, current, previous).await, 0);
        snapshot.commit().await.unwrap();

        assert_eq!(post_count(&reader, tenant, current, previous).await, 1);
        assert_eq!(
            load_user_stats_snapshot(&reader, tenant, current, previous)
                .await
                .unwrap()
                .total_count,
            1
        );
    }

    #[tokio::test]
    async fn sqlite_dashboard_compares_instants_and_keeps_stable_tenant_order() {
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("test database");
        db.execute_unprepared(
            "CREATE TABLE users (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, \
             email TEXT NOT NULL, name TEXT, created_at TEXT NOT NULL)",
        )
        .await
        .expect("create users");
        let tenant = Uuid::from_u128(100);
        for (id, owner, created_at) in [
            (1, tenant, "2026-01-02T00:00:00+00:00"),
            (2, tenant, "2026-01-01T22:00:00-02:00"),
            (3, tenant, "2026-01-02T04:59:59.999999999+05:00"),
            (4, tenant, "2026-01-01T00:00:00Z"),
            (5, tenant, "2025-12-31T23:59:59.999999999Z"),
            (6, Uuid::from_u128(200), "2026-01-03T00:00:00Z"),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO users (id, tenant_id, email, created_at) VALUES (?1, ?2, ?3, ?4)",
                [
                    Uuid::from_u128(id).into(),
                    owner.into(),
                    "test@example.com".into(),
                    created_at.into(),
                ],
            ))
            .await
            .expect("insert fixture");
        }
        let current = "2026-01-02T00:00:00Z".parse().unwrap();
        let previous = "2026-01-01T00:00:00Z".parse().unwrap();
        assert_eq!(
            load_user_stats_snapshot(&db, tenant, current, previous)
                .await
                .unwrap(),
            DashboardUserStatsSnapshot {
                total_count: 5,
                current_count: 2,
                previous_count: 2,
            }
        );
        let recent = load_recent_user_activity(&db, tenant, 3).await.unwrap();
        assert_eq!(
            recent.iter().map(|user| user.id).collect::<Vec<_>>(),
            [2, 1, 3].map(Uuid::from_u128)
        );
    }
}
