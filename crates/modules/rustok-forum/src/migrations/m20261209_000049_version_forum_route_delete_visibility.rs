use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match manager.get_database_backend() {
            DatabaseBackend::Postgres => POSTGRES_UP,
            DatabaseBackend::Sqlite => SQLITE_UP,
            backend => {
                return Err(DbErr::Custom(format!(
                    "Forum route deletion generations do not support {backend:?}"
                )));
            }
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = manager.get_database_backend();
        let sql = match backend {
            DatabaseBackend::Postgres => POSTGRES_DOWN,
            DatabaseBackend::Sqlite => SQLITE_DOWN,
            _ => {
                return Err(DbErr::Custom(format!(
                    "Forum route deletion generations do not support {backend:?}"
                )));
            }
        };
        let db = manager.get_connection();
        // A downgrade cannot represent more than one historical generation.
        // Never discard an immutable disclosure snapshot to make it fit.
        if db.query_one_raw(Statement::from_string(
            backend,
            "SELECT 1 FROM forum_topic_route_tombstone_visibility WHERE deletion_generation > 1 LIMIT 1".to_string(),
        )).await?.is_some() {
            return Err(DbErr::Custom(
                "Cannot downgrade Forum route deletion history after a repeated deletion".into(),
            ));
        }
        db.execute_unprepared(sql).await?;
        Ok(())
    }
}

const POSTGRES_UP: &str = r#"
ALTER TABLE forum_topic_route_tombstone_channels
    DROP CONSTRAINT fk_forum_topic_route_tombstone_channels_snapshot,
    DROP CONSTRAINT pk_forum_topic_route_tombstone_channels,
    ADD COLUMN deletion_generation BIGINT NOT NULL DEFAULT 1
        CHECK (deletion_generation > 0);
ALTER TABLE forum_topic_route_tombstone_visibility
    DROP CONSTRAINT pk_forum_topic_route_tombstone_visibility,
    ADD COLUMN deletion_generation BIGINT NOT NULL DEFAULT 1
        CHECK (deletion_generation > 0),
    ADD CONSTRAINT pk_forum_topic_route_tombstone_visibility
        PRIMARY KEY (tenant_id, topic_id, deletion_generation);
ALTER TABLE forum_topic_route_tombstone_channels
    ADD CONSTRAINT pk_forum_topic_route_tombstone_channels
        PRIMARY KEY (tenant_id, topic_id, deletion_generation, channel_slug),
    ADD CONSTRAINT fk_forum_topic_route_tombstone_channels_snapshot
        FOREIGN KEY (tenant_id, topic_id, deletion_generation)
        REFERENCES forum_topic_route_tombstone_visibility (tenant_id, topic_id, deletion_generation)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    ALTER COLUMN deletion_generation DROP DEFAULT;
ALTER TABLE forum_topic_route_tombstone_visibility ALTER COLUMN deletion_generation DROP DEFAULT;
"#;

const POSTGRES_DOWN: &str = r#"
ALTER TABLE forum_topic_route_tombstone_channels
    DROP CONSTRAINT fk_forum_topic_route_tombstone_channels_snapshot,
    DROP CONSTRAINT pk_forum_topic_route_tombstone_channels,
    DROP COLUMN deletion_generation;
ALTER TABLE forum_topic_route_tombstone_visibility
    DROP CONSTRAINT pk_forum_topic_route_tombstone_visibility,
    DROP COLUMN deletion_generation,
    ADD CONSTRAINT pk_forum_topic_route_tombstone_visibility PRIMARY KEY (tenant_id, topic_id);
ALTER TABLE forum_topic_route_tombstone_channels
    ADD CONSTRAINT pk_forum_topic_route_tombstone_channels PRIMARY KEY (tenant_id, topic_id, channel_slug),
    ADD CONSTRAINT fk_forum_topic_route_tombstone_channels_snapshot
        FOREIGN KEY (tenant_id, topic_id)
        REFERENCES forum_topic_route_tombstone_visibility (tenant_id, topic_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT;
"#;

const SQLITE_UP: &str = r#"
DROP TRIGGER forum_topic_route_tombstone_channel_delete;
DROP TRIGGER forum_topic_route_tombstone_channel_update;
DROP TRIGGER forum_topic_route_tombstone_visibility_delete;
DROP TRIGGER forum_topic_route_tombstone_visibility_update;
DROP INDEX idx_forum_topic_route_tombstone_channel_lookup;
ALTER TABLE forum_topic_route_tombstone_channels RENAME TO forum_topic_route_tombstone_channels_prior;
ALTER TABLE forum_topic_route_tombstone_visibility RENAME TO forum_topic_route_tombstone_visibility_prior;
CREATE TABLE IF NOT EXISTS forum_topic_route_tombstone_visibility (
    tenant_id TEXT NOT NULL,
    topic_id TEXT NOT NULL,
    deletion_generation INTEGER NOT NULL CHECK (deletion_generation > 0),
    publicly_disclosable INTEGER NOT NULL,
    route_channel_restricted INTEGER NOT NULL,
    route_channel_count INTEGER NOT NULL,
    route_channel_digest TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (tenant_id, topic_id, deletion_generation),
    FOREIGN KEY (tenant_id, topic_id)
        REFERENCES forum_topics (tenant_id, id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    CHECK (topic_id <> '00000000-0000-0000-0000-000000000000'),
    CHECK (publicly_disclosable IN (0, 1)),
    CHECK (route_channel_restricted IN (0, 1)),
    CHECK (
        route_channel_count >= 0
        AND route_channel_restricted = CASE WHEN route_channel_count > 0 THEN 1 ELSE 0 END
    ),
    CHECK (
        length(route_channel_digest) = 64
        AND route_channel_digest = lower(route_channel_digest)
        AND route_channel_digest NOT GLOB '*[^0-9a-f]*'
    )
);

CREATE TABLE IF NOT EXISTS forum_topic_route_tombstone_channels (
    tenant_id TEXT NOT NULL,
    topic_id TEXT NOT NULL,
    deletion_generation INTEGER NOT NULL CHECK (deletion_generation > 0),
    channel_slug TEXT NOT NULL,
    PRIMARY KEY (tenant_id, topic_id, deletion_generation, channel_slug),
    FOREIGN KEY (tenant_id, topic_id, deletion_generation)
        REFERENCES forum_topic_route_tombstone_visibility (tenant_id, topic_id, deletion_generation)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    CHECK (
        length(channel_slug) BETWEEN 1 AND 128
        AND channel_slug = lower(channel_slug)
        AND channel_slug = trim(channel_slug)
        AND instr(channel_slug, char(10)) = 0
        AND instr(channel_slug, char(13)) = 0
    )
);

CREATE INDEX IF NOT EXISTS idx_forum_topic_route_tombstone_channel_lookup
    ON forum_topic_route_tombstone_channels (tenant_id, channel_slug, topic_id);

CREATE TRIGGER IF NOT EXISTS forum_topic_route_tombstone_visibility_update
BEFORE UPDATE ON forum_topic_route_tombstone_visibility
BEGIN
    SELECT RAISE(ABORT, 'forum topic route tombstone visibility is append-only');
END;

CREATE TRIGGER IF NOT EXISTS forum_topic_route_tombstone_visibility_delete
BEFORE DELETE ON forum_topic_route_tombstone_visibility
BEGIN
    SELECT RAISE(ABORT, 'forum topic route tombstone visibility is append-only');
END;

CREATE TRIGGER IF NOT EXISTS forum_topic_route_tombstone_channel_update
BEFORE UPDATE ON forum_topic_route_tombstone_channels
BEGIN
    SELECT RAISE(ABORT, 'forum topic route tombstone visibility is append-only');
END;

CREATE TRIGGER IF NOT EXISTS forum_topic_route_tombstone_channel_delete
BEFORE DELETE ON forum_topic_route_tombstone_channels
BEGIN
    SELECT RAISE(ABORT, 'forum topic route tombstone visibility is append-only');
END;

INSERT INTO forum_topic_route_tombstone_visibility (tenant_id, topic_id, publicly_disclosable, route_channel_restricted, route_channel_count, route_channel_digest, created_at, deletion_generation)
SELECT tenant_id, topic_id, publicly_disclosable, route_channel_restricted, route_channel_count, route_channel_digest, created_at, 1 FROM forum_topic_route_tombstone_visibility_prior;
INSERT INTO forum_topic_route_tombstone_channels (tenant_id, topic_id, channel_slug, deletion_generation)
SELECT tenant_id, topic_id, channel_slug, 1 FROM forum_topic_route_tombstone_channels_prior;
DROP TABLE forum_topic_route_tombstone_channels_prior;
DROP TABLE forum_topic_route_tombstone_visibility_prior;
"#;

const SQLITE_DOWN: &str = r#"
DROP TRIGGER forum_topic_route_tombstone_channel_delete;
DROP TRIGGER forum_topic_route_tombstone_channel_update;
DROP TRIGGER forum_topic_route_tombstone_visibility_delete;
DROP TRIGGER forum_topic_route_tombstone_visibility_update;
DROP INDEX idx_forum_topic_route_tombstone_channel_lookup;
ALTER TABLE forum_topic_route_tombstone_channels RENAME TO forum_topic_route_tombstone_channels_prior;
ALTER TABLE forum_topic_route_tombstone_visibility RENAME TO forum_topic_route_tombstone_visibility_prior;
CREATE TABLE IF NOT EXISTS forum_topic_route_tombstone_visibility (
    tenant_id TEXT NOT NULL,
    topic_id TEXT NOT NULL,
    publicly_disclosable INTEGER NOT NULL,
    route_channel_restricted INTEGER NOT NULL,
    route_channel_count INTEGER NOT NULL,
    route_channel_digest TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (tenant_id, topic_id),
    FOREIGN KEY (tenant_id, topic_id)
        REFERENCES forum_topics (tenant_id, id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    CHECK (topic_id <> '00000000-0000-0000-0000-000000000000'),
    CHECK (publicly_disclosable IN (0, 1)),
    CHECK (route_channel_restricted IN (0, 1)),
    CHECK (
        route_channel_count >= 0
        AND route_channel_restricted = CASE WHEN route_channel_count > 0 THEN 1 ELSE 0 END
    ),
    CHECK (
        length(route_channel_digest) = 64
        AND route_channel_digest = lower(route_channel_digest)
        AND route_channel_digest NOT GLOB '*[^0-9a-f]*'
    )
);

CREATE TABLE IF NOT EXISTS forum_topic_route_tombstone_channels (
    tenant_id TEXT NOT NULL,
    topic_id TEXT NOT NULL,
    channel_slug TEXT NOT NULL,
    PRIMARY KEY (tenant_id, topic_id, channel_slug),
    FOREIGN KEY (tenant_id, topic_id)
        REFERENCES forum_topic_route_tombstone_visibility (tenant_id, topic_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    CHECK (
        length(channel_slug) BETWEEN 1 AND 128
        AND channel_slug = lower(channel_slug)
        AND channel_slug = trim(channel_slug)
        AND instr(channel_slug, char(10)) = 0
        AND instr(channel_slug, char(13)) = 0
    )
);

CREATE INDEX IF NOT EXISTS idx_forum_topic_route_tombstone_channel_lookup
    ON forum_topic_route_tombstone_channels (tenant_id, channel_slug, topic_id);

CREATE TRIGGER IF NOT EXISTS forum_topic_route_tombstone_visibility_update
BEFORE UPDATE ON forum_topic_route_tombstone_visibility
BEGIN
    SELECT RAISE(ABORT, 'forum topic route tombstone visibility is append-only');
END;

CREATE TRIGGER IF NOT EXISTS forum_topic_route_tombstone_visibility_delete
BEFORE DELETE ON forum_topic_route_tombstone_visibility
BEGIN
    SELECT RAISE(ABORT, 'forum topic route tombstone visibility is append-only');
END;

CREATE TRIGGER IF NOT EXISTS forum_topic_route_tombstone_channel_update
BEFORE UPDATE ON forum_topic_route_tombstone_channels
BEGIN
    SELECT RAISE(ABORT, 'forum topic route tombstone visibility is append-only');
END;

CREATE TRIGGER IF NOT EXISTS forum_topic_route_tombstone_channel_delete
BEFORE DELETE ON forum_topic_route_tombstone_channels
BEGIN
    SELECT RAISE(ABORT, 'forum topic route tombstone visibility is append-only');
END;

INSERT INTO forum_topic_route_tombstone_visibility (tenant_id, topic_id, publicly_disclosable, route_channel_restricted, route_channel_count, route_channel_digest, created_at)
SELECT tenant_id, topic_id, publicly_disclosable, route_channel_restricted, route_channel_count, route_channel_digest, created_at FROM forum_topic_route_tombstone_visibility_prior;
INSERT INTO forum_topic_route_tombstone_channels (tenant_id, topic_id, channel_slug)
SELECT tenant_id, topic_id, channel_slug FROM forum_topic_route_tombstone_channels_prior;
DROP TABLE forum_topic_route_tombstone_channels_prior;
DROP TABLE forum_topic_route_tombstone_visibility_prior;
"#;
