use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DbBackend, DbErr, Statement};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BlogPostStatsSnapshot {
    pub total_count: i64,
    pub current_count: i64,
    pub previous_count: i64,
}

/// Counts persisted Blog posts in all statuses by creation time for one tenant.
/// The caller admits reporting access. All counts come from one database statement.
pub async fn load_blog_post_stats_snapshot(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    current_period_start: DateTime<Utc>,
    previous_period_start: DateTime<Utc>,
) -> Result<BlogPostStatsSnapshot, DbErr> {
    if tenant_id.is_nil() || current_period_start < previous_period_start {
        return Err(DbErr::Custom(
            "invalid Blog post statistics scope or periods".into(),
        ));
    }

    let backend = db.get_database_backend();
    let sql = match backend {
        DbBackend::Postgres => {
            r#"
            SELECT COUNT(*) AS total_count,
                COUNT(*) FILTER (WHERE created_at >= $2) AS current_count,
                COUNT(*) FILTER (WHERE created_at >= $3 AND created_at < $2) AS previous_count
            FROM blog_posts WHERE tenant_id = $1
        "#
        }
        // Blog stores UTC timestamps through the same SQLx date-time encoding
        // used for these bound period boundaries.
        DbBackend::Sqlite => {
            r#"
            SELECT COUNT(*) AS total_count,
                COUNT(*) FILTER (WHERE created_at >= ?2) AS current_count,
                COUNT(*) FILTER (WHERE created_at >= ?3 AND created_at < ?2) AS previous_count
            FROM blog_posts WHERE tenant_id = ?1
        "#
        }
        _ => {
            return Err(DbErr::Custom(format!(
                "Blog post statistics do not support {backend:?}"
            )));
        }
    };
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            [
                tenant_id.into(),
                current_period_start.into(),
                previous_period_start.into(),
            ],
        ))
        .await?
        .ok_or_else(|| {
            DbErr::Custom("Blog post statistics aggregate did not return a row".into())
        })?;
    Ok(BlogPostStatsSnapshot {
        total_count: row.try_get("", "total_count")?,
        current_count: row.try_get("", "current_count")?,
        previous_count: row.try_get("", "previous_count")?,
    })
}
