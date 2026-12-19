use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

// One identity space for both slots and all tenants in this owner database.
// The committed-generation registry is intentionally not a Media hold or
// pending-attempt ledger. Removing a slot never frees its identity for reuse.
const POSTGRES_UP: &str = r#"
LOCK TABLE taxonomy_category_presentations IN ACCESS EXCLUSIVE MODE;
CREATE TABLE taxonomy_category_media_assignment_ids (
    assignment_id UUID PRIMARY KEY CHECK (assignment_id <> '00000000-0000-0000-0000-000000000000'::uuid)
);
DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM taxonomy_category_presentations
        WHERE (image_assignment_id IS NOT NULL AND
               (image_media_id IS NULL OR image_media_id = '00000000-0000-0000-0000-000000000000'::uuid))
           OR (cover_assignment_id IS NOT NULL AND
               (cover_media_id IS NULL OR cover_media_id = '00000000-0000-0000-0000-000000000000'::uuid))
    ) THEN
        RAISE EXCEPTION 'Invalid protected Category Media asset';
    END IF;
END;
$$;
INSERT INTO taxonomy_category_media_assignment_ids (assignment_id)
SELECT image_assignment_id FROM taxonomy_category_presentations WHERE image_assignment_id IS NOT NULL
UNION ALL
SELECT cover_assignment_id FROM taxonomy_category_presentations WHERE cover_assignment_id IS NOT NULL;

CREATE FUNCTION taxonomy_reserve_category_media_assignment_ids() RETURNS trigger
LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
DECLARE
    old_image UUID;
    old_cover UUID;
BEGIN
    IF TG_OP = 'UPDATE' THEN
        old_image := OLD.image_assignment_id;
        old_cover := OLD.cover_assignment_id;
        IF (old_image IS NOT NULL AND NEW.image_assignment_id = old_image AND
            (NEW.image_media_id IS DISTINCT FROM OLD.image_media_id OR
             NEW.tenant_id IS DISTINCT FROM OLD.tenant_id OR NEW.term_id IS DISTINCT FROM OLD.term_id))
           OR (old_cover IS NOT NULL AND NEW.cover_assignment_id = old_cover AND
            (NEW.cover_media_id IS DISTINCT FROM OLD.cover_media_id OR
             NEW.tenant_id IS DISTINCT FROM OLD.tenant_id OR NEW.term_id IS DISTINCT FROM OLD.term_id))
        THEN
            RAISE EXCEPTION 'Category Media assignment cannot change its owner or asset';
        END IF;
    END IF;
    IF (NEW.image_assignment_id IS NOT NULL AND
        (NEW.image_media_id IS NULL OR NEW.image_media_id = '00000000-0000-0000-0000-000000000000'::uuid))
       OR (NEW.cover_assignment_id IS NOT NULL AND
        (NEW.cover_media_id IS NULL OR NEW.cover_media_id = '00000000-0000-0000-0000-000000000000'::uuid))
    THEN
        RAISE EXCEPTION 'Invalid protected Category Media asset';
    END IF;
    IF NEW.image_assignment_id IS NOT NULL AND NEW.image_assignment_id IS DISTINCT FROM old_image THEN
        INSERT INTO taxonomy_category_media_assignment_ids VALUES (NEW.image_assignment_id);
    END IF;
    IF NEW.cover_assignment_id IS NOT NULL AND NEW.cover_assignment_id IS DISTINCT FROM old_cover THEN
        INSERT INTO taxonomy_category_media_assignment_ids VALUES (NEW.cover_assignment_id);
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER taxonomy_category_media_generation_guard
AFTER INSERT OR UPDATE ON taxonomy_category_presentations
FOR EACH ROW EXECUTE FUNCTION taxonomy_reserve_category_media_assignment_ids();

CREATE FUNCTION taxonomy_preserve_category_media_assignment_ids() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Committed Category Media assignment IDs are permanent';
END;
$$;
CREATE TRIGGER taxonomy_category_media_assignment_ids_immutable
BEFORE UPDATE OR DELETE OR TRUNCATE ON taxonomy_category_media_assignment_ids
FOR EACH STATEMENT EXECUTE FUNCTION taxonomy_preserve_category_media_assignment_ids();
"#;

const POSTGRES_DOWN: &str = r#"
DROP TRIGGER taxonomy_category_media_generation_guard ON taxonomy_category_presentations;
DROP FUNCTION taxonomy_reserve_category_media_assignment_ids();
DROP TABLE taxonomy_category_media_assignment_ids;
DROP FUNCTION taxonomy_preserve_category_media_assignment_ids();
"#;

// SQLite UUIDs may be stored as 16-byte blobs or text. Normalize to a
// single key so mixed representations cannot evade cross-slot uniqueness.
fn sqlite_key(column: &str) -> String {
    format!(
        "CASE WHEN typeof({column}) = 'blob' THEN lower(hex({column})) ELSE lower(replace(CAST({column} AS TEXT), '-', '')) END"
    )
}

fn sqlite_valid(key: &str) -> String {
    format!(
        "(length({key}) = 32 AND ({key}) NOT GLOB '*[^0-9a-f]*' AND ({key}) <> '00000000000000000000000000000000')"
    )
}

fn sqlite_reservation(slot: &str, update: bool) -> String {
    let assignment = format!("NEW.{slot}_assignment_id");
    let asset = format!("NEW.{slot}_media_id");
    let key = sqlite_key(&assignment);
    let valid_asset = sqlite_valid(&sqlite_key(&asset));
    let valid_key = sqlite_valid(&key);
    let changed = if update {
        format!(" AND {assignment} IS NOT OLD.{slot}_assignment_id")
    } else {
        String::new()
    };
    let condition = format!("{assignment} IS NOT NULL{changed}");
    // RAISE(ABORT) is deliberate: an outer INSERT OR IGNORE or REPLACE
    // must not suppress the reservation's uniqueness check.
    format!(
        r#"
    SELECT CASE WHEN {assignment} IS NOT NULL AND
        ({asset} IS NULL OR NOT {valid_asset} OR NOT {valid_key})
        THEN RAISE(ABORT, 'Invalid protected Category Media identity') END;
    SELECT CASE WHEN {condition} AND EXISTS (
        SELECT 1 FROM taxonomy_category_media_assignment_ids WHERE assignment_id = ({key})
    ) THEN RAISE(ABORT, 'Category Media assignment identity already used') END;
    INSERT INTO taxonomy_category_media_assignment_ids (assignment_id)
        SELECT ({key}) WHERE {condition};
"#
    )
}

fn sqlite_up() -> String {
    let image_key = sqlite_key("image_assignment_id");
    let cover_key = sqlite_key("cover_assignment_id");
    let image_asset = sqlite_valid(&sqlite_key("image_media_id"));
    let cover_asset = sqlite_valid(&sqlite_key("cover_media_id"));
    let insert_image = sqlite_reservation("image", false);
    let insert_cover = sqlite_reservation("cover", false);
    let update_image = sqlite_reservation("image", true);
    let update_cover = sqlite_reservation("cover", true);
    format!(
        r#"
CREATE TABLE taxonomy_category_media_assignment_ids (
    assignment_id TEXT NOT NULL PRIMARY KEY CHECK (
        length(assignment_id) = 32 AND assignment_id NOT GLOB '*[^0-9a-f]*'
        AND assignment_id <> '00000000000000000000000000000000'
    )
);
-- A NULL projection for a corrupt protected asset deliberately fails the
-- NOT NULL constraint, rolling back the migration rather than hiding it.
INSERT INTO taxonomy_category_media_assignment_ids (assignment_id)
SELECT CASE WHEN image_media_id IS NOT NULL AND {image_asset} THEN ({image_key}) END
FROM taxonomy_category_presentations WHERE image_assignment_id IS NOT NULL
UNION ALL
SELECT CASE WHEN cover_media_id IS NOT NULL AND {cover_asset} THEN ({cover_key}) END
FROM taxonomy_category_presentations WHERE cover_assignment_id IS NOT NULL;

CREATE TRIGGER taxonomy_category_media_generation_insert
AFTER INSERT ON taxonomy_category_presentations
FOR EACH ROW BEGIN
{insert_image}
{insert_cover}
END;
CREATE TRIGGER taxonomy_category_media_generation_update
AFTER UPDATE ON taxonomy_category_presentations
FOR EACH ROW BEGIN
    SELECT CASE WHEN
        (OLD.image_assignment_id IS NOT NULL AND NEW.image_assignment_id IS OLD.image_assignment_id AND
         (NEW.image_media_id IS NOT OLD.image_media_id OR NEW.tenant_id IS NOT OLD.tenant_id OR NEW.term_id IS NOT OLD.term_id))
        OR (OLD.cover_assignment_id IS NOT NULL AND NEW.cover_assignment_id IS OLD.cover_assignment_id AND
         (NEW.cover_media_id IS NOT OLD.cover_media_id OR NEW.tenant_id IS NOT OLD.tenant_id OR NEW.term_id IS NOT OLD.term_id))
        THEN RAISE(ABORT, 'Category Media assignment cannot change its owner or asset') END;
{update_image}
{update_cover}
END;

-- SQLite REPLACE can implicitly delete a conflicting row without firing
-- DELETE triggers when recursive_triggers is disabled. Protect the target.
CREATE TRIGGER taxonomy_category_media_generation_replace_insert_guard
BEFORE INSERT ON taxonomy_category_presentations
FOR EACH ROW WHEN EXISTS (
    SELECT 1 FROM taxonomy_category_presentations
    WHERE tenant_id = NEW.tenant_id AND term_id = NEW.term_id
        AND (image_assignment_id IS NOT NULL OR cover_assignment_id IS NOT NULL)
) BEGIN
    SELECT RAISE(ABORT, 'Protected Category Media presentation cannot be replaced');
END;
CREATE TRIGGER taxonomy_category_media_generation_replace_update_guard
BEFORE UPDATE ON taxonomy_category_presentations
FOR EACH ROW WHEN (NEW.tenant_id IS NOT OLD.tenant_id OR NEW.term_id IS NOT OLD.term_id)
AND EXISTS (
    SELECT 1 FROM taxonomy_category_presentations
    WHERE tenant_id = NEW.tenant_id AND term_id = NEW.term_id
        AND (image_assignment_id IS NOT NULL OR cover_assignment_id IS NOT NULL)
) BEGIN
    SELECT RAISE(ABORT, 'Protected Category Media presentation cannot be replaced');
END;

CREATE TRIGGER taxonomy_category_media_assignment_ids_update_guard
BEFORE UPDATE ON taxonomy_category_media_assignment_ids
BEGIN SELECT RAISE(ABORT, 'Committed Category Media assignment IDs are permanent'); END;
CREATE TRIGGER taxonomy_category_media_assignment_ids_delete_guard
BEFORE DELETE ON taxonomy_category_media_assignment_ids
BEGIN SELECT RAISE(ABORT, 'Committed Category Media assignment IDs are permanent'); END;
"#
    )
}

const SQLITE_DOWN: &str = r#"
DROP TRIGGER taxonomy_category_media_generation_insert;
DROP TRIGGER taxonomy_category_media_generation_update;
DROP TRIGGER taxonomy_category_media_generation_replace_insert_guard;
DROP TRIGGER taxonomy_category_media_generation_replace_update_guard;
DROP TABLE taxonomy_category_media_assignment_ids;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match manager.get_database_backend() {
            DbBackend::Postgres => POSTGRES_UP.to_owned(),
            DbBackend::Sqlite => sqlite_up(),
            backend => {
                return Err(DbErr::Custom(format!(
                    "Category Media assignment registry unsupported on {backend:?}"
                )));
            }
        };
        let txn = manager.get_connection().begin().await?;
        txn.execute_unprepared(&sql).await?;
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = manager.get_database_backend();
        let sql = match backend {
            DbBackend::Postgres => POSTGRES_DOWN,
            DbBackend::Sqlite => SQLITE_DOWN,
            _ => {
                return Err(DbErr::Custom(format!(
                    "Category Media assignment registry unsupported on {backend:?}"
                )));
            }
        };
        let txn = manager.get_connection().begin().await?;
        match backend {
            DbBackend::Postgres => {
                txn.execute_unprepared("LOCK TABLE taxonomy_category_presentations, taxonomy_category_media_assignment_ids IN ACCESS EXCLUSIVE MODE").await?;
            }
            DbBackend::Sqlite => {
                // Acquire the writer reservation without changing any identity.
                txn.execute_unprepared("UPDATE taxonomy_category_media_assignment_ids SET assignment_id = assignment_id WHERE 1 = 0").await?;
            }
            _ => unreachable!(),
        }
        if txn
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM taxonomy_category_media_assignment_ids LIMIT 1".to_owned(),
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Custom(
                "Cannot discard committed Category Media assignment identity history".into(),
            ));
        }
        txn.execute_unprepared(sql).await?;
        txn.commit().await
    }
}
