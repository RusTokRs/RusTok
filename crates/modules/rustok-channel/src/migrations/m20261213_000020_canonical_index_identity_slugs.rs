use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        change_normalizer(manager, true).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        change_normalizer(manager, false).await
    }
}

async fn change_normalizer(manager: &SchemaManager<'_>, canonical: bool) -> Result<(), DbErr> {
    match manager.get_database_backend() {
        // The Index identity snapshot and generation triggers are PostgreSQL-only.
        DbBackend::Sqlite => return Ok(()),
        DbBackend::Postgres => {}
        backend => {
            return Err(DbErr::Custom(format!(
                "Channel Index identity normalization does not support {backend:?}"
            )));
        }
    }

    let txn = manager.get_connection().begin().await?;
    // Drain identity writers before replacing their trigger and invalidating
    // existing witnesses. Readers may continue on their previous MVCC snapshot.
    txn.execute_unprepared("LOCK TABLE channels IN SHARE ROW EXCLUSIVE MODE")
        .await?;
    if canonical {
        txn.execute_unprepared(CANONICAL_SLUG).await?;
    }
    let comparison = if canonical {
        r#"rustok_channel_canonical_index_slug(OLD.slug) COLLATE "C"
           IS NOT DISTINCT FROM rustok_channel_canonical_index_slug(NEW.slug) COLLATE "C""#
    } else {
        "lower(btrim(OLD.slug)) IS NOT DISTINCT FROM lower(btrim(NEW.slug))"
    };
    txn.execute_unprepared(&TRACK_IDENTITY.replace("__SLUG_COMPARISON__", comparison))
        .await?;
    if !canonical {
        txn.execute_unprepared("DROP FUNCTION rustok_channel_canonical_index_slug(TEXT)")
            .await?;
    }
    // Existing Product witnesses were resolved with a different predicate.
    // Bump every live tenant, even when no Channel row itself changed.
    // A missing historical generation must be repaired explicitly.
    txn.execute_unprepared(INVALIDATE_WITNESSES).await?;
    txn.commit().await
}

// Match Rust str::trim and to_ascii_lowercase, regardless of the database
// locale. Non-ASCII case distinctions are part of the Channel slug identity.
const CANONICAL_SLUG: &str = r#"
CREATE FUNCTION rustok_channel_canonical_index_slug(value TEXT)
RETURNS TEXT LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
AS $$
    SELECT translate(
        btrim(value, U&'\0009\000A\000B\000C\000D\0020\0085\00A0\1680\2000\2001\2002\2003\2004\2005\2006\2007\2008\2009\200A\2028\2029\202F\205F\3000'),
        'ABCDEFGHIJKLMNOPQRSTUVWXYZ', 'abcdefghijklmnopqrstuvwxyz'
    )
$$;
"#;

const TRACK_IDENTITY: &str = r#"
CREATE OR REPLACE FUNCTION rustok_channel_track_index_identity_generation()
RETURNS trigger
LANGUAGE plpgsql
AS $$
DECLARE
    old_tenant UUID;
    new_tenant UUID;
BEGIN
    IF TG_OP = 'INSERT' THEN
        PERFORM rustok_channel_bump_index_identity_generation(NEW.tenant_id);
        RETURN NEW;
    END IF;

    IF TG_OP = 'DELETE' THEN
        PERFORM rustok_channel_bump_index_identity_generation(OLD.tenant_id);
        RETURN OLD;
    END IF;

    IF OLD.id IS NOT DISTINCT FROM NEW.id
       AND OLD.tenant_id IS NOT DISTINCT FROM NEW.tenant_id
       AND __SLUG_COMPARISON__
    THEN
        RETURN NEW;
    END IF;

    IF OLD.tenant_id = NEW.tenant_id THEN
        PERFORM rustok_channel_bump_index_identity_generation(NEW.tenant_id);
        RETURN NEW;
    END IF;

    old_tenant := OLD.tenant_id;
    new_tenant := NEW.tenant_id;
    IF old_tenant::text < new_tenant::text THEN
        PERFORM rustok_channel_bump_index_identity_generation(old_tenant);
        PERFORM rustok_channel_bump_index_identity_generation(new_tenant);
    ELSE
        PERFORM rustok_channel_bump_index_identity_generation(new_tenant);
        PERFORM rustok_channel_bump_index_identity_generation(old_tenant);
    END IF;

    RETURN NEW;
END;
$$;
"#;

const INVALIDATE_WITNESSES: &str = r#"
DO $$
DECLARE
    live_tenant UUID;
BEGIN
    FOR live_tenant IN
        SELECT DISTINCT tenant_id FROM channels ORDER BY tenant_id
    LOOP
        IF NOT EXISTS (
            SELECT 1 FROM channel_index_identity_generations WHERE tenant_id = live_tenant
        ) THEN
            RAISE EXCEPTION 'Channel Index identity generation missing for tenant %', live_tenant;
        END IF;
        PERFORM rustok_channel_bump_index_identity_generation(live_tenant);
    END LOOP;
END;
$$;
"#;
