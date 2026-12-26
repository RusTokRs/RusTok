use crate::entities::blog_post;
use chrono::{DateTime, Utc};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DbBackend, DbErr, QuerySelect,
    sea_query::{Expr, ExprTrait, Func},
};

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
    storage: rustok_api::StorageScope,
    current_period_start: DateTime<Utc>,
    previous_period_start: DateTime<Utc>,
) -> Result<BlogPostStatsSnapshot, DbErr> {
    if current_period_start < previous_period_start {
        return Err(DbErr::Custom(
            "invalid Blog post statistics scope or periods".into(),
        ));
    }

    let backend = db.get_database_backend();
    if !matches!(backend, DbBackend::Postgres | DbBackend::Sqlite) {
        return Err(DbErr::Custom(format!(
            "Blog post statistics do not support {backend:?}"
        )));
    }
    let created = blog_post::Column::CreatedAt;
    let current = created.gte(current_period_start);
    let previous = created
        .gte(previous_period_start)
        .and(created.lt(current_period_start));
    let (total_count, current_count, previous_count) = storage
        .rows::<blog_post::Entity>()
        .select_only()
        .expr(Expr::cust("COUNT(*)"))
        .expr(Func::count(
            Expr::case(current, 1).finally(Option::<i32>::None),
        ))
        .expr(Func::count(
            Expr::case(previous, 1).finally(Option::<i32>::None),
        ))
        .into_tuple::<(i64, i64, i64)>()
        .one(db)
        .await?
        .ok_or_else(|| {
            DbErr::Custom("Blog post statistics aggregate did not return a row".into())
        })?;
    Ok(BlogPostStatsSnapshot {
        total_count,
        current_count,
        previous_count,
    })
}
