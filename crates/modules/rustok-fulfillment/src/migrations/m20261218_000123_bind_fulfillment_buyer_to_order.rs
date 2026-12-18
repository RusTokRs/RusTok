//! The embedded Order snapshot is the authority for the persisted fulfillment buyer.
//! Only the relational check changes; older migration history and rows stay intact.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{DatabaseBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        install_guard(manager, BuyerGuard::Order).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        install_guard(manager, BuyerGuard::Customer).await
    }
}

#[derive(Clone, Copy)]
enum BuyerGuard {
    Order,
    Customer,
}

async fn install_guard(manager: &SchemaManager<'_>, guard: BuyerGuard) -> Result<(), DbErr> {
    let db = manager.get_connection();
    let backend = db.get_database_backend();
    let txn = db.begin().await?;
    match backend {
        DatabaseBackend::Postgres => {
            // Lock parent then child while validating and replacing the guard.
            txn.execute_unprepared(
                "LOCK TABLE orders IN SHARE MODE;
                 LOCK TABLE fulfillments IN SHARE ROW EXCLUSIVE MODE;",
            )
            .await?;
            if matches!(guard, BuyerGuard::Customer) {
                txn.execute_unprepared("LOCK TABLE customers IN SHARE MODE;")
                    .await?;
            }
            txn.execute_unprepared(&postgres_guard(guard)).await?;
        }
        DatabaseBackend::Sqlite => {
            // Transactional DDL acquires the writer lock before checking rows.
            txn.execute_unprepared(&sqlite_guard(guard)).await?;
        }
        _ => {
            return Err(DbErr::Custom(
                "fulfillment buyer integrity migration requires PostgreSQL or SQLite".into(),
            ));
        }
    }

    let mismatch = match guard {
        BuyerGuard::Order => {
            let equality = match backend {
                DatabaseBackend::Postgres => "o.customer_id IS NOT DISTINCT FROM f.customer_id",
                _ => "o.customer_id IS f.customer_id",
            };
            format!(
                "NOT EXISTS (
                SELECT 1 FROM orders o WHERE o.id = f.order_id
                    AND o.tenant_id = f.tenant_id AND {equality}
            )"
            )
        }
        BuyerGuard::Customer => "f.customer_id IS NOT NULL AND NOT EXISTS (
            SELECT 1 FROM customers c WHERE c.id = f.customer_id AND c.tenant_id = f.tenant_id
        )"
        .into(),
    };
    let inconsistent = txn
        .query_one_raw(Statement::from_string(
            backend,
            format!("SELECT 1 FROM fulfillments f WHERE {mismatch} LIMIT 1"),
        ))
        .await?;
    if inconsistent.is_some() {
        txn.rollback().await?;
        return Err(DbErr::Custom(match guard {
            BuyerGuard::Order =>
                "existing fulfillment does not match its order buyer; reconcile it before retrying",
            BuyerGuard::Customer =>
                "cannot restore the Customer guard while external-only fulfillment buyers exist",
        }.into()));
    }
    txn.commit().await
}

fn postgres_guard(guard: BuyerGuard) -> String {
    let (order_fields, order_target, buyer_declaration, buyer_guard) = match guard {
        BuyerGuard::Order => (
            "tenant_id, customer_id",
            "order_tenant, order_customer",
            "order_customer UUID;",
            r#"
        IF NEW.customer_id IS DISTINCT FROM order_customer THEN
            RAISE EXCEPTION 'fulfillment buyer does not match the order'
                USING ERRCODE = '23514';
        END IF;"#,
        ),
        BuyerGuard::Customer => (
            "tenant_id",
            "order_tenant",
            "customer_tenant UUID;",
            r#"
        IF NEW.customer_id IS NOT NULL THEN
            SELECT tenant_id INTO customer_tenant FROM customers WHERE id = NEW.customer_id;
            IF customer_tenant IS NULL THEN
                RAISE EXCEPTION 'customer % does not exist', NEW.customer_id USING ERRCODE = '23503';
            END IF;
            IF customer_tenant <> NEW.tenant_id THEN
                RAISE EXCEPTION 'fulfillment and customer belong to different tenants'
                    USING ERRCODE = '23514';
            END IF;
        END IF;"#,
        ),
    };
    format!(
        r#"
CREATE OR REPLACE FUNCTION enforce_fulfillment_ownership()
RETURNS trigger AS $$
DECLARE
    order_tenant UUID;
    option_tenant UUID;
    {buyer_declaration}
    fulfillment_order UUID;
    line_order UUID;
BEGIN
    IF TG_TABLE_NAME = 'fulfillments' THEN
        SELECT {order_fields} INTO {order_target}
        FROM orders WHERE id = NEW.order_id;
        IF order_tenant IS NULL THEN
            RAISE EXCEPTION 'order % does not exist', NEW.order_id
                USING ERRCODE = '23503';
        END IF;
        IF order_tenant <> NEW.tenant_id THEN
            RAISE EXCEPTION 'fulfillment and order belong to different tenants'
                USING ERRCODE = '23514';
        END IF;
        IF NEW.shipping_option_id IS NOT NULL THEN
            SELECT tenant_id INTO option_tenant
            FROM shipping_options WHERE id = NEW.shipping_option_id;
            IF option_tenant IS NULL THEN
                RAISE EXCEPTION 'shipping option % does not exist', NEW.shipping_option_id
                    USING ERRCODE = '23503';
            END IF;
            IF option_tenant <> NEW.tenant_id THEN
                RAISE EXCEPTION 'fulfillment and shipping option belong to different tenants'
                    USING ERRCODE = '23514';
            END IF;
        END IF;
        {buyer_guard}
        RETURN NEW;
    END IF;

    SELECT order_id INTO fulfillment_order
    FROM fulfillments WHERE id = NEW.fulfillment_id;
    SELECT order_id INTO line_order
    FROM order_line_items WHERE id = NEW.order_line_item_id;
    IF fulfillment_order IS NULL OR line_order IS NULL THEN
        RAISE EXCEPTION 'fulfillment item references missing fulfillment or order line'
            USING ERRCODE = '23503';
    END IF;
    IF fulfillment_order <> line_order THEN
        RAISE EXCEPTION 'fulfillment item order line belongs to another order'
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;
"#
    )
}

const SQLITE_GUARD_BODY: &str = r#"
    SELECT CASE WHEN NEW.status NOT IN ('pending', 'shipped', 'delivered', 'cancelled')
        THEN RAISE(ABORT, 'invalid fulfillment status') END;
    SELECT CASE WHEN NOT (
        (NEW.status = 'pending'
            AND NEW.shipped_at IS NULL AND NEW.delivered_at IS NULL AND NEW.cancelled_at IS NULL)
        OR (NEW.status = 'shipped'
            AND NEW.shipped_at IS NOT NULL AND NEW.delivered_at IS NULL AND NEW.cancelled_at IS NULL
            AND NEW.carrier IS NOT NULL AND trim(NEW.carrier) <> ''
            AND NEW.tracking_number IS NOT NULL AND trim(NEW.tracking_number) <> '')
        OR (NEW.status = 'delivered'
            AND NEW.shipped_at IS NOT NULL AND NEW.delivered_at IS NOT NULL AND NEW.cancelled_at IS NULL
            AND NEW.carrier IS NOT NULL AND trim(NEW.carrier) <> ''
            AND NEW.tracking_number IS NOT NULL AND trim(NEW.tracking_number) <> '')
        OR (NEW.status = 'cancelled'
            AND NEW.delivered_at IS NULL AND NEW.cancelled_at IS NOT NULL)
    ) THEN RAISE(ABORT, 'invalid fulfillment lifecycle') END;
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM orders o
        WHERE o.id = NEW.order_id AND o.tenant_id = NEW.tenant_id
    ) THEN RAISE(ABORT, 'fulfillment order tenant mismatch') END;
    SELECT CASE WHEN NEW.shipping_option_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM shipping_options so
        WHERE so.id = NEW.shipping_option_id AND so.tenant_id = NEW.tenant_id
    ) THEN RAISE(ABORT, 'fulfillment shipping option tenant mismatch') END;
"#;

fn sqlite_guard(guard: BuyerGuard) -> String {
    let buyer_guard = match guard {
        BuyerGuard::Order => {
            r#"
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM orders o
        WHERE o.id = NEW.order_id AND o.tenant_id = NEW.tenant_id
            AND o.customer_id IS NEW.customer_id
    ) THEN RAISE(ABORT, 'fulfillment buyer does not match the order') END;
"#
        }
        BuyerGuard::Customer => {
            r#"
    SELECT CASE WHEN NEW.customer_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM customers c WHERE c.id = NEW.customer_id AND c.tenant_id = NEW.tenant_id
    ) THEN RAISE(ABORT, 'fulfillment customer tenant mismatch') END;
"#
        }
    };
    format!(
        r#"
        DROP TRIGGER fulfillments_integrity_guard_insert;
        DROP TRIGGER fulfillments_integrity_guard_update;

        CREATE TRIGGER fulfillments_integrity_guard_insert
        BEFORE INSERT ON fulfillments FOR EACH ROW BEGIN
            {SQLITE_GUARD_BODY}
            {buyer_guard}
        END;

        CREATE TRIGGER fulfillments_integrity_guard_update
        BEFORE UPDATE OF tenant_id, order_id, shipping_option_id, customer_id, status, carrier,
            tracking_number, shipped_at, delivered_at, cancelled_at
        ON fulfillments FOR EACH ROW BEGIN
            {SQLITE_GUARD_BODY}
            {buyer_guard}
        END;
        "#,
    )
}
