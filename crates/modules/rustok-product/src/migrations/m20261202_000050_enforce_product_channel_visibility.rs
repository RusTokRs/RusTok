use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DatabaseBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DatabaseBackend::Postgres {
            return Err(DbErr::Custom(
                "rustok-product migrations require PostgreSQL".to_owned(),
            ));
        }

        manager
            .get_connection()
            .execute_unprepared(
                r#"
CREATE FUNCTION rustok_product_channel_visibility_valid(document JSONB)
RETURNS BOOLEAN
LANGUAGE plpgsql IMMUTABLE PARALLEL SAFE
AS $$
DECLARE
    slugs JSONB;
BEGIN
    IF jsonb_typeof(document) IS DISTINCT FROM 'object' THEN
        RETURN false;
    END IF;
    IF NOT (document ? 'channel_visibility') THEN
        RETURN true;
    END IF;

    slugs := document #> '{channel_visibility,allowed_channel_slugs}';
    IF jsonb_typeof(document -> 'channel_visibility') IS DISTINCT FROM 'object'
        OR jsonb_typeof(slugs) IS DISTINCT FROM 'array' THEN
        RETURN false;
    END IF;
    IF jsonb_array_length(slugs) > 1024 THEN
        RETURN false;
    END IF;

    -- Match Rust str::trim and ASCII lowercasing independently of database collation.
    RETURN (
        SELECT COALESCE(bool_and(
            jsonb_typeof(slug) = 'string'
            AND octet_length(slug #>> '{}') BETWEEN 1 AND 100
            AND (slug #>> '{}') COLLATE "C" = translate(
                btrim(slug #>> '{}', U&'\0009\000A\000B\000C\000D\0020\0085\00A0\1680\2000\2001\2002\2003\2004\2005\2006\2007\2008\2009\200A\2028\2029\202F\205F\3000'),
                'ABCDEFGHIJKLMNOPQRSTUVWXYZ', 'abcdefghijklmnopqrstuvwxyz'
            ) COLLATE "C"
        ), true)
        AND count(*) = count(DISTINCT (slug #>> '{}') COLLATE "C")
        FROM jsonb_array_elements(slugs) AS entries(slug)
    );
END;
$$;

CREATE FUNCTION rustok_product_enforce_channel_visibility()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF NOT rustok_product_channel_visibility_valid(NEW.metadata) THEN
        RAISE check_violation USING
            MESSAGE = 'Invalid Product channel visibility metadata',
            TABLE = TG_TABLE_NAME,
            SCHEMA = TG_TABLE_SCHEMA,
            CONSTRAINT = TG_NAME;
    END IF;
    RETURN NULL;
END;
$$;

-- Keep the old trigger function for rollback. Only the validator is attached to products.
DROP TRIGGER trg_products_normalize_channel_visibility ON products;
CREATE TRIGGER trg_products_enforce_channel_visibility
AFTER INSERT OR UPDATE OF metadata ON products
FOR EACH ROW EXECUTE FUNCTION rustok_product_enforce_channel_visibility();
"#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
DROP TRIGGER trg_products_enforce_channel_visibility ON products;
DROP FUNCTION rustok_product_enforce_channel_visibility();
DROP FUNCTION rustok_product_channel_visibility_valid(JSONB);
CREATE TRIGGER trg_products_normalize_channel_visibility
BEFORE INSERT OR UPDATE OF metadata ON products
FOR EACH ROW EXECUTE FUNCTION rustok_product_normalize_channel_visibility();
"#,
            )
            .await?;
        Ok(())
    }
}
