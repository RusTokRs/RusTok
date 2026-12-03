use chrono::{DateTime, FixedOffset, Utc};
use futures_util::TryStreamExt;
use rust_decimal::Decimal;
use rustok_core::money;
use sea_orm::{ConnectionTrait, DbBackend, DbErr, Statement, StreamTrait};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OrderStatsSnapshot {
    pub total_orders: i64,
    pub total_revenue: i64,
    pub current_orders: i64,
    pub previous_orders: i64,
    pub current_revenue: i64,
    pub previous_revenue: i64,
}

impl OrderStatsSnapshot {
    fn merge(&mut self, other: Self) -> Result<(), DbErr> {
        fn add(left: i64, right: i64) -> Result<i64, DbErr> {
            left.checked_add(right)
                .ok_or_else(|| DbErr::Custom("order statistics exceed the supported range".into()))
        }

        self.total_orders = add(self.total_orders, other.total_orders)?;
        self.total_revenue = add(self.total_revenue, other.total_revenue)?;
        self.current_orders = add(self.current_orders, other.current_orders)?;
        self.previous_orders = add(self.previous_orders, other.previous_orders)?;
        self.current_revenue = add(self.current_revenue, other.current_revenue)?;
        self.previous_revenue = add(self.previous_revenue, other.previous_revenue)?;
        Ok(())
    }
}

/// Counts saved orders and sums their placement totals in currency minor units.
pub async fn load_order_stats_snapshot<C>(
    db: &C,
    tenant_id: Uuid,
    current_period_start: DateTime<Utc>,
    previous_period_start: DateTime<Utc>,
) -> Result<OrderStatsSnapshot, DbErr>
where
    C: ConnectionTrait + StreamTrait,
{
    if tenant_id.is_nil() {
        return Err(DbErr::Custom("tenant_id must not be nil".into()));
    }
    if current_period_start < previous_period_start {
        return Err(DbErr::Custom(
            "current_period_start must be greater than or equal to previous_period_start".into(),
        ));
    }

    match ConnectionTrait::get_database_backend(db) {
        DbBackend::Postgres => {
            load_postgres_snapshot(db, tenant_id, current_period_start, previous_period_start).await
        }
        DbBackend::Sqlite => {
            load_sqlite_snapshot(db, tenant_id, current_period_start, previous_period_start).await
        }
        backend => Err(DbErr::Custom(format!(
            "order statistics do not support {backend:?}"
        ))),
    }
}

async fn load_postgres_snapshot(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    current_period_start: DateTime<Utc>,
    previous_period_start: DateTime<Utc>,
) -> Result<OrderStatsSnapshot, DbErr> {
    let minor_unit_factors = [
        (0, money::ZERO_DECIMAL_CURRENCIES),
        (3, money::THREE_DECIMAL_CURRENCIES),
        (4, money::FOUR_DECIMAL_CURRENCIES),
    ]
    .into_iter()
    .flat_map(|(exponent, codes)| {
        let factor = 10_i32.pow(exponent);
        codes.iter().map(move |code| (*code, factor))
    })
    .collect::<std::collections::BTreeMap<_, _>>();

    // Round each order before summing, as when publishing OrderPlaced. PostgreSQL
    // computes the snapshot over one statement and returns one row per currency.
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"
            WITH amounts AS (
                SELECT created_at, currency_code, total_amount,
                       ROUND(total_amount * COALESCE(
                           ($4::jsonb ->> UPPER(BTRIM(currency_code)))::integer,
                           $5::integer
                       ))::bigint AS minor_units
                FROM orders
                WHERE tenant_id = $1
            )
            SELECT currency_code,
                   BOOL_OR(total_amount < 0) AS negative_amount,
                   COUNT(*) AS total_orders,
                   SUM(minor_units)::bigint AS total_revenue,
                   COUNT(*) FILTER (WHERE created_at >= $2) AS current_orders,
                   COUNT(*) FILTER (WHERE created_at >= $3 AND created_at < $2) AS previous_orders,
                   COALESCE(SUM(minor_units) FILTER (WHERE created_at >= $2), 0)::bigint AS current_revenue,
                   COALESCE(SUM(minor_units) FILTER (WHERE created_at >= $3 AND created_at < $2), 0)::bigint AS previous_revenue
            FROM amounts
            GROUP BY currency_code
            "#,
            [
                tenant_id.into(),
                current_period_start.into(),
                previous_period_start.into(),
                serde_json::json!(minor_unit_factors).into(),
                10_i32.pow(u32::from(money::DEFAULT_MINOR_UNIT_EXPONENT)).into(),
            ],
        ))
        .await?;

    let mut snapshot = OrderStatsSnapshot::default();
    for row in rows {
        let currency: String = row.try_get("", "currency_code")?;
        money::currency_exponent(&currency).map_err(money_error)?;
        if row.try_get("", "negative_amount")? {
            return Err(DbErr::Custom(
                "stored order total must not be negative".into(),
            ));
        }
        snapshot.merge(OrderStatsSnapshot {
            total_orders: row.try_get("", "total_orders")?,
            total_revenue: row.try_get("", "total_revenue")?,
            current_orders: row.try_get("", "current_orders")?,
            previous_orders: row.try_get("", "previous_orders")?,
            current_revenue: row.try_get("", "current_revenue")?,
            previous_revenue: row.try_get("", "previous_revenue")?,
        })?;
    }
    Ok(snapshot)
}

async fn load_sqlite_snapshot(
    db: &impl StreamTrait,
    tenant_id: Uuid,
    current_period_start: DateTime<Utc>,
    previous_period_start: DateTime<Utc>,
) -> Result<OrderStatsSnapshot, DbErr> {
    // SQLite NUMERIC values may use REAL storage. Read the stored decimal
    // rendering and aggregate in integer minor units instead of summing REALs.
    let rows = db
        .stream_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT created_at, currency_code, CAST(total_amount AS TEXT) AS amount \
             FROM orders WHERE tenant_id = ?1",
            [tenant_id.into()],
        ))
        .await?;
    let mut rows = std::pin::pin!(rows);

    let mut snapshot = OrderStatsSnapshot::default();
    while let Some(row) = rows.try_next().await? {
        let currency: String = row.try_get("", "currency_code")?;
        let created_at: DateTime<FixedOffset> = row.try_get("", "created_at")?;
        let amount: String = row.try_get("", "amount")?;
        let amount: Decimal = amount
            .parse()
            .map_err(|error| DbErr::Custom(format!("invalid stored order amount: {error}")))?;
        if amount < Decimal::ZERO {
            return Err(DbErr::Custom(
                "stored order total must not be negative".into(),
            ));
        }
        let revenue = money::to_minor_units(amount, &currency).map_err(money_error)?;
        let current = created_at >= current_period_start;
        let previous = !current && created_at >= previous_period_start;
        snapshot.merge(OrderStatsSnapshot {
            total_orders: 1,
            total_revenue: revenue,
            current_orders: i64::from(current),
            previous_orders: i64::from(previous),
            current_revenue: if current { revenue } else { 0 },
            previous_revenue: if previous { revenue } else { 0 },
        })?;
    }
    Ok(snapshot)
}

fn money_error(error: money::MoneyError) -> DbErr {
    DbErr::Custom(format!("invalid stored order money: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use sea_orm::{Database, DatabaseTransaction, TransactionTrait};

    #[tokio::test]
    async fn sqlite_order_statistics_use_owner_rows() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        check_snapshot(&db.begin().await.unwrap()).await;
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_ORDER_ANALYTICS_TEST_DATABASE_URL for a PostgreSQL test connection"]
    async fn postgres_order_statistics_use_owner_rows() {
        let url = std::env::var("RUSTOK_ORDER_ANALYTICS_TEST_DATABASE_URL")
            .expect("isolated test database connection");
        let db = Database::connect(&url).await.unwrap();
        check_snapshot(&db.begin().await.unwrap()).await;
    }

    async fn check_snapshot(txn: &DatabaseTransaction) {
        txn.execute_unprepared(
            "CREATE TEMPORARY TABLE orders (
                id uuid PRIMARY KEY,
                tenant_id uuid NOT NULL,
                created_at timestamp with time zone NOT NULL,
                status varchar(32) NOT NULL,
                currency_code varchar(3) NOT NULL,
                total_amount decimal NOT NULL
            )",
        )
        .await
        .unwrap();

        let tenant = Uuid::new_v4();
        let current = "2026-12-01T00:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let previous = current - Duration::days(7);
        assert_eq!(
            load_order_stats_snapshot(txn, tenant, current, previous)
                .await
                .unwrap(),
            OrderStatsSnapshot::default()
        );

        let offset = FixedOffset::east_opt(3 * 3600).unwrap();
        for (created_at, status, currency, amount) in [
            (
                previous - Duration::seconds(1),
                "cancelled",
                "USD",
                "10.005",
            ),
            (previous, "pending", "USD", "0.005"),
            (current - Duration::seconds(1), "pending", "USD", "0.005"),
            (current, "paid", "JPY", "1.5"),
            (current, "pending", "KWD", "1.2345"),
            (current, "pending", "CLF", "0.00005"),
        ] {
            insert_order(
                txn,
                tenant,
                created_at.with_timezone(&offset),
                status,
                currency,
                amount,
            )
            .await;
        }
        insert_order(
            txn,
            Uuid::new_v4(),
            current.fixed_offset(),
            "pending",
            "USD",
            "99",
        )
        .await;
        let rolled_back = txn.begin().await.unwrap();
        insert_order(
            &rolled_back,
            tenant,
            current.fixed_offset(),
            "pending",
            "USD",
            "20",
        )
        .await;
        rolled_back.rollback().await.unwrap();

        assert_eq!(
            load_order_stats_snapshot(txn, tenant, current, previous)
                .await
                .unwrap(),
            OrderStatsSnapshot {
                total_orders: 6,
                total_revenue: 2241,
                current_orders: 3,
                previous_orders: 2,
                current_revenue: 1238,
                previous_revenue: 2,
            }
        );
        assert_eq!(
            load_order_stats_snapshot(txn, tenant, current, current)
                .await
                .unwrap()
                .previous_orders,
            0
        );
        assert!(
            load_order_stats_snapshot(txn, tenant, previous, current)
                .await
                .is_err()
        );
        assert!(
            load_order_stats_snapshot(txn, Uuid::nil(), current, previous)
                .await
                .is_err()
        );

        let large_order = Uuid::new_v4();
        insert_order(
            txn,
            large_order,
            current.fixed_offset(),
            "pending",
            "JPY",
            "9007199254740993",
        )
        .await;
        assert_eq!(
            load_order_stats_snapshot(txn, large_order, current, previous)
                .await
                .unwrap()
                .total_revenue,
            9_007_199_254_740_993
        );

        let overflow = Uuid::new_v4();
        for currency in ["USD", "EUR"] {
            insert_order(
                txn,
                overflow,
                current.fixed_offset(),
                "pending",
                currency,
                "60000000000000000",
            )
            .await;
        }
        assert!(
            load_order_stats_snapshot(txn, overflow, current, previous)
                .await
                .unwrap_err()
                .to_string()
                .contains("order statistics exceed the supported range")
        );

        let invalid_money = Uuid::new_v4();
        insert_order(
            txn,
            invalid_money,
            current.fixed_offset(),
            "pending",
            "XAU",
            "1",
        )
        .await;
        assert!(
            load_order_stats_snapshot(txn, invalid_money, current, previous)
                .await
                .unwrap_err()
                .to_string()
                .contains("no decimal minor unit")
        );
    }

    async fn insert_order(
        txn: &DatabaseTransaction,
        tenant: Uuid,
        created_at: DateTime<FixedOffset>,
        status: &str,
        currency: &str,
        amount: &str,
    ) {
        txn.execute_raw(Statement::from_sql_and_values(
            ConnectionTrait::get_database_backend(txn),
            "INSERT INTO orders (id, tenant_id, created_at, status, currency_code, total_amount) \
             VALUES ($1, $2, $3, $4, $5, $6)",
            [
                Uuid::new_v4().into(),
                tenant.into(),
                created_at.into(),
                status.into(),
                currency.into(),
                amount.parse::<Decimal>().unwrap().into(),
            ],
        ))
        .await
        .unwrap();
    }
}
