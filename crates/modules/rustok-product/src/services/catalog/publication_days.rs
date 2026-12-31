//! Exact counts and a seek boundary for the unfiltered storefront.
use super::*;
use sea_orm::{DatabaseTransaction, DbBackend, DbErr, FromQueryResult, sea_query::Expr};

pub(super) enum PublicationWindow {
    First(i64),
    Located(Bucket),
}

#[derive(FromQueryResult)]
pub(super) struct Bucket {
    total: i64,
    day_start: i64,
    span_seconds: i64,
    preceding: i64,
    day_count: i64,
}

pub(super) struct Seek {
    pub skip: u64,
    pub reverse: bool,
    pub boundary: Expr,
    pub continuation: Option<(u64, Expr)>,
}

impl PublicationWindow {
    pub(super) fn total(&self) -> CommerceResult<u64> {
        u64::try_from(match self {
            Self::First(total) => *total,
            Self::Located(bucket) => bucket.total,
        })
        .map_err(|_| DbErr::Custom("Negative publication total".into()).into())
    }

    pub(super) fn bucket(self) -> Option<Bucket> {
        match self {
            Self::First(_) => None,
            Self::Located(bucket) => Some(bucket),
        }
    }
}

impl Bucket {
    pub(super) fn seek(
        &self,
        backend: DbBackend,
        direction: StorefrontProductSortDirection,
        offset: u64,
        take: u64,
    ) -> CommerceResult<Seek> {
        let skip = u64::try_from(self.preceding)
            .ok()
            .and_then(|n| offset.checked_sub(n))
            .ok_or_else(|| DbErr::Custom("Invalid publication prefix".into()))?;
        // When the entire page fits inside the day, either edge is valid.
        // A deep cross-day page can read both sides outward from midnight.
        let available = u64::try_from(self.day_count)
            .ok()
            .and_then(|n| n.checked_sub(skip))
            .filter(|&n| n > 0)
            .ok_or_else(|| DbErr::Custom("Invalid publication day count".into()))?;
        let split = available < take && skip > take;
        let (skip, reverse) = match available.checked_sub(take) {
            None if split => (0, true),
            Some(tail) if tail < skip => (tail, true),
            _ => (skip, false),
        };
        let ascending = (direction == StorefrontProductSortDirection::Asc) != reverse;
        let boundary = if ascending {
            self.day_start
        } else {
            self.day_start
                .checked_add(self.span_seconds)
                .ok_or_else(|| DbErr::Custom("Invalid publication day".into()))?
        };
        let predicate = |ascending| -> CommerceResult<Expr> {
            let sql = match (backend, ascending) {
                (DbBackend::Postgres, true) => "products.published_at >= to_timestamp($1::bigint)",
                (DbBackend::Postgres, false) => "products.published_at < to_timestamp($1::bigint)",
                (DbBackend::Sqlite, true) => "products.published_at >= ?",
                (DbBackend::Sqlite, false) => "products.published_at < ?",
                _ => {
                    return Err(
                        DbErr::Custom("Unsupported publication index backend".into()).into(),
                    );
                }
            };
            Ok(Expr::cust_with_values(sql, [boundary]))
        };
        Ok(Seek {
            skip,
            reverse,
            boundary: predicate(ascending)?,
            continuation: if split {
                Some((available, predicate(!ascending)?))
            } else {
                None
            },
        })
    }
}

pub(super) fn eligible(query: &StorefrontProductListQuery) -> bool {
    // Explicitly classify every field so new filters cannot silently reuse a wider total.
    let StorefrontProductListQuery {
        search,
        category_id,
        tag_id,
        sort_by,
        sort_direction: _,
        attribute_filters,
        currency_code: _,
        price_filter,
        probe_price_filter: _,
        page: _,
        per_page: _,
    } = query;
    *sort_by == StorefrontProductSortBy::PublishedAt
        && search.is_none()
        && category_id.is_none()
        && tag_id.is_none()
        && attribute_filters.is_empty()
        && price_filter.is_none()
}

pub(super) async fn locate(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    channel: Option<&str>,
    direction: StorefrontProductSortDirection,
    offset: u64,
    limit: u64,
) -> CommerceResult<Option<PublicationWindow>> {
    let backend = tx.get_database_backend();
    // Portable entity tests can omit the PostgreSQL projection. The immutable
    // scale fixture supplies integer Unix timestamps and its own offline build.
    if backend == DbBackend::Sqlite {
        let exists = Statement::from_string(
            backend,
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='product_publication_days'",
        );
        if tx.query_one_raw(exists).await?.is_none() {
            return Ok(None);
        }
    }
    let channel = helpers::normalize_public_channel_slug(channel).unwrap_or_default();
    // OFFSET 0 already starts on the correct index edge in either direction.
    // Only the exact total is required; do not locate or re-read a boundary.
    if offset == 0 {
        let predicate = bucket_predicate(backend, &channel, 86400)?;
        let sql = format!(
            "SELECT CAST(COALESCE(SUM(items), 0) AS BIGINT) AS total FROM product_publication_days WHERE {predicate}"
        );
        let row = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                sql,
                [tenant_id.into(), channel.into()],
            ))
            .await?
            .ok_or_else(|| DbErr::Custom("Missing publication total".into()))?;
        return Ok(Some(PublicationWindow::First(row.try_get("", "total")?)));
    }
    let order = match direction {
        StorefrontProductSortDirection::Asc => "ASC",
        StorefrontProductSortDirection::Desc => "DESC",
    };
    let position = i64::try_from(offset)
        .map_err(|_| CommerceError::Validation("Invalid catalog offset".into()))?;
    let mut day = locate_bucket(tx, tenant_id, &channel, order, position, None).await?;
    let local = position - day.preceding;
    // Keep cheap edges and pages crossing midnight on the single daily lookup.
    if position < day.total
        && local > 1024
        && u64::try_from(day.day_count - local).is_ok_and(|n| n.saturating_sub(limit) > 1024)
    {
        let hour =
            locate_bucket(tx, tenant_id, &channel, order, local, Some(day.day_start)).await?;
        if hour.total != day.day_count {
            return Err(DbErr::Custom("Publication hour counts disagree with day".into()).into());
        }
        day.preceding += hour.preceding;
        day.day_start = hour.day_start;
        day.day_count = hour.day_count;
        day.span_seconds = hour.span_seconds;
    }
    Ok(Some(PublicationWindow::Located(day)))
}

async fn locate_bucket(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    channel: &str,
    order: &str,
    offset: i64,
    within_day: Option<i64>,
) -> CommerceResult<Bucket> {
    let backend = tx.get_database_backend();
    let mut values = vec![tenant_id.into(), channel.to_owned().into(), offset.into()];
    let (span, bounds) = if let Some(start) = within_day {
        let end = start
            .checked_add(86400)
            .ok_or_else(|| DbErr::Custom("Invalid publication day".into()))?;
        values.extend([sea_orm::Value::from(start), end.into()]);
        (
            3600,
            if backend == DbBackend::Postgres {
                "AND day_start >= $4 AND day_start < $5"
            } else {
                "AND day_start >= ?4 AND day_start < ?5"
            },
        )
    } else {
        (86400, "")
    };
    let predicate = format!("{} {bounds}", bucket_predicate(backend, channel, span)?);
    let position = if backend == DbBackend::Postgres {
        "$3"
    } else {
        "?3"
    };
    let sql = {
        let buckets = if channel.is_empty() {
            format!("SELECT day_start, items AS n FROM product_publication_days WHERE {predicate}")
        } else {
            format!(
                "SELECT day_start, SUM(items) AS n FROM product_publication_days WHERE {predicate} GROUP BY day_start"
            )
        };
        format!(
            r#"WITH ranked AS (
                SELECT day_start, n, SUM(n) OVER (ORDER BY day_start {order}) AS through
                FROM ({buckets}) AS buckets
            ), located AS (
                SELECT *, through > CAST({position} AS BIGINT)
                    AND through - n <= CAST({position} AS BIGINT) AS selected
                FROM ranked
            )
            SELECT COALESCE(MAX(day_start) FILTER (WHERE selected), 0) AS day_start,
                   CAST({span} AS BIGINT) AS span_seconds,
                   CAST(MAX(through) AS BIGINT) AS total,
                   CAST(COALESCE(MAX(through - n) FILTER (WHERE selected), 0) AS BIGINT) AS preceding,
                   CAST(COALESCE(MAX(n) FILTER (WHERE selected), 0) AS BIGINT) AS day_count
            FROM located HAVING COUNT(*) > 0"#
        )
    };
    let row = Bucket::find_by_statement(Statement::from_sql_and_values(backend, sql, values))
        .one(tx)
        .await?;
    Ok(row.unwrap_or(Bucket {
        total: 0,
        preceding: 0,
        day_count: 0,
        day_start: 0,
        span_seconds: span,
    }))
}

fn bucket_predicate(backend: DbBackend, channel: &str, span: i64) -> CommerceResult<String> {
    let (tenant, slug) = match backend {
        DbBackend::Postgres => ("$1", "$2"),
        DbBackend::Sqlite => ("?1", "?2"),
        _ => return Err(DbErr::Custom("Unsupported publication index backend".into()).into()),
    };
    // Global visibility has exactly one counter per interval. Named channels
    // combine two disjoint scopes and may have two rows at a boundary.
    let scope = if channel.is_empty() {
        format!("channel = {slug}")
    } else {
        format!("channel IN ('', {slug})")
    };
    Ok(format!(
        "tenant_id = {tenant} AND {scope} AND span_seconds = {span}"
    ))
}
