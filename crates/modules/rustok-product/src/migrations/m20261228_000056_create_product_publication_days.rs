use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{DatabaseBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

// The same projection is used to backfill and to aggregate statement transition tables.
// The empty channel denotes global visibility and cannot be an authored channel slug.
fn contributions(source: &str, delta: i32) -> String {
    format!(
        r#"
        SELECT p.tenant_id, scope.channel,
               grain.span_seconds,
               floor(extract(epoch FROM p.published_at) / grain.span_seconds)::bigint * grain.span_seconds AS day_start,
               {delta} AS delta
        FROM {source} p
        CROSS JOIN (VALUES (86400), (3600)) grain(span_seconds)
        CROSS JOIN LATERAL unnest(rustok_product_publication_channels(p.metadata)) AS scope(channel)
        WHERE p.status = 'active' AND p.published_at IS NOT NULL"#
    )
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DatabaseBackend::Postgres {
            return Err(DbErr::Custom(
                "rustok-product migrations require PostgreSQL".into(),
            ));
        }
        let db = manager.get_connection().begin().await?;
        db.execute_unprepared(r#"
LOCK TABLE products IN SHARE ROW EXCLUSIVE MODE;
CREATE TABLE product_publication_days (
    tenant_id UUID NOT NULL,
    channel TEXT COLLATE "C" NOT NULL,
    span_seconds INTEGER NOT NULL CHECK (span_seconds IN (3600, 86400)),
    day_start BIGINT NOT NULL,
    items BIGINT NOT NULL CHECK (items >= 0),
    PRIMARY KEY (tenant_id, channel, span_seconds, day_start)
);

CREATE FUNCTION rustok_product_publication_channels(document JSONB)
RETURNS text[] LANGUAGE SQL IMMUTABLE PARALLEL SAFE AS $$
    SELECT CASE
        WHEN rustok_product_channel_visibility_valid(document) IS NOT TRUE THEN ARRAY[]::text[]
        WHEN COALESCE(document #> '{channel_visibility,allowed_channel_slugs}', '[]'::jsonb) = '[]'::jsonb
            THEN ARRAY['']::text[]
        ELSE ARRAY(SELECT jsonb_array_elements_text(document #> '{channel_visibility,allowed_channel_slugs}'))
    END
$$;

CREATE INDEX idx_products_publication_seek ON products
    (tenant_id, status, published_at, created_at, id) WHERE published_at IS NOT NULL;

CREATE FUNCTION rustok_product_clear_publication_days() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM product_publication_days;
    RETURN NULL;
END;
$$;
CREATE TRIGGER trg_products_clear_publication_days AFTER TRUNCATE ON products
FOR EACH STATEMENT EXECUTE FUNCTION rustok_product_clear_publication_days();
"#).await?;
        let current = contributions("products", 1);
        db.execute_unprepared(&format!(
            r#"
            INSERT INTO product_publication_days (tenant_id, channel, span_seconds, day_start, items)
            SELECT tenant_id, channel COLLATE "C", span_seconds, day_start, count(*)
            FROM ({current}) entries GROUP BY 1,2,3,4;
        "#
        ))
        .await?;

        let added = contributions("new_products", 1);
        let removed = contributions("old_products", -1);
        let changed = format!("{removed} UNION ALL {added}");
        for (event, tables, changes) in [
            ("insert", "NEW TABLE AS new_products", added),
            ("delete", "OLD TABLE AS old_products", removed),
            (
                "update",
                "OLD TABLE AS old_products NEW TABLE AS new_products",
                changed,
            ),
        ] {
            // Apply only the net change once per key, in lock order even for bulk moves.
            db.execute_unprepared(&format!(r#"
CREATE FUNCTION rustok_product_publication_{event}() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    d record;
BEGIN
    FOR d IN
        SELECT tenant_id, channel COLLATE "C" AS channel, span_seconds, day_start, sum(delta) AS amount
        FROM ({changes}) entries
        GROUP BY 1,2,3,4 HAVING sum(delta) <> 0 ORDER BY 1,2,3,4
    LOOP
        IF d.amount > 0 THEN
            INSERT INTO product_publication_days AS target (tenant_id,channel,span_seconds,day_start,items)
            VALUES (d.tenant_id,d.channel,d.span_seconds,d.day_start,d.amount)
            ON CONFLICT (tenant_id,channel,span_seconds,day_start)
            DO UPDATE SET items = target.items + EXCLUDED.items;
        ELSE
            UPDATE product_publication_days SET items = items + d.amount
            WHERE tenant_id = d.tenant_id AND channel = d.channel AND span_seconds = d.span_seconds AND day_start = d.day_start;
            IF NOT FOUND THEN
                RAISE EXCEPTION 'Missing Product publication day';
            END IF;
            DELETE FROM product_publication_days
            WHERE tenant_id = d.tenant_id AND channel = d.channel AND span_seconds = d.span_seconds AND day_start = d.day_start AND items = 0;
        END IF;
    END LOOP;
    RETURN NULL;
END;
$$;
CREATE TRIGGER trg_products_publication_{event} AFTER {event} ON products
REFERENCING {tables} FOR EACH STATEMENT EXECUTE FUNCTION rustok_product_publication_{event}();
"#)).await?;
        }
        db.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
DROP TRIGGER trg_products_publication_insert ON products;
DROP TRIGGER trg_products_publication_delete ON products;
DROP TRIGGER trg_products_publication_update ON products;
DROP TRIGGER trg_products_clear_publication_days ON products;
DROP FUNCTION rustok_product_publication_insert();
DROP FUNCTION rustok_product_publication_delete();
DROP FUNCTION rustok_product_publication_update();
DROP FUNCTION rustok_product_clear_publication_days();
DROP FUNCTION rustok_product_publication_channels(JSONB);
DROP INDEX idx_products_publication_seek;
DROP TABLE product_publication_days;
"#,
            )
            .await?;
        Ok(())
    }
}
