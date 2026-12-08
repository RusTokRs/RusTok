use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => up_postgres(manager).await,
            DatabaseBackend::Sqlite => up_sqlite(manager).await,
            backend => Err(DbErr::Custom(format!(
                "rustok-forum mention relation migration does not support {backend:?}"
            ))),
        }
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        super::m20260722_000005_seed_forum_relation_revisions::ensure_no_quote_content_snapshots(
            manager,
        )
        .await?;
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => down_postgres(manager).await,
            DatabaseBackend::Sqlite => down_sqlite(manager).await,
            backend => Err(DbErr::Custom(format!(
                "rustok-forum mention relation rollback does not support {backend:?}"
            ))),
        }
    }
}

async fn up_postgres(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .get_connection()
        .execute_unprepared(
            r#"
CREATE TABLE IF NOT EXISTS forum_relation_revisions (
    revision_id BIGSERIAL PRIMARY KEY,
    tenant_id UUID NOT NULL,
    target_kind VARCHAR(16) NOT NULL,
    target_id UUID NOT NULL,
    locale VARCHAR(32) NOT NULL,
    projection_fingerprint VARCHAR(64) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT chk_forum_relation_revision_fingerprint
        CHECK (projection_fingerprint = 'unmaterialized' OR length(projection_fingerprint) = 64),
    CONSTRAINT chk_forum_relation_revision_kind
        CHECK (target_kind IN ('topic', 'reply')),
    CONSTRAINT uq_forum_relation_revision_identity
        UNIQUE (tenant_id, target_kind, target_id, locale, revision_id),
    CONSTRAINT uq_forum_relation_revision_target
        UNIQUE (tenant_id, target_kind, target_id, revision_id)
);

CREATE INDEX IF NOT EXISTS idx_forum_relation_revision_stream
    ON forum_relation_revisions
        (tenant_id, target_kind, target_id, locale, revision_id DESC);

CREATE TABLE IF NOT EXISTS forum_user_mentions (
    tenant_id UUID NOT NULL,
    source_kind VARCHAR(16) NOT NULL,
    source_id UUID NOT NULL,
    source_locale VARCHAR(32) NOT NULL,
    source_revision_id BIGINT NOT NULL,
    mentioned_user_id UUID NOT NULL,
    handle_snapshot VARCHAR(32) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (
        tenant_id,
        source_kind,
        source_id,
        source_locale,
        source_revision_id,
        mentioned_user_id
    ),
    CONSTRAINT chk_forum_user_mentions_source_kind
        CHECK (source_kind IN ('topic', 'reply')),
    CONSTRAINT chk_forum_user_mentions_handle
        CHECK (char_length(handle_snapshot) BETWEEN 3 AND 32),
    CONSTRAINT fk_forum_user_mentions_revision
        FOREIGN KEY (source_revision_id)
        REFERENCES forum_relation_revisions (revision_id)
        ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS forum_audience_mentions (
    tenant_id UUID NOT NULL,
    source_kind VARCHAR(16) NOT NULL,
    source_id UUID NOT NULL,
    source_locale VARCHAR(32) NOT NULL,
    source_revision_id BIGINT NOT NULL,
    audience VARCHAR(32) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (
        tenant_id,
        source_kind,
        source_id,
        source_locale,
        source_revision_id,
        audience
    ),
    CONSTRAINT chk_forum_audience_mentions_source_kind
        CHECK (source_kind IN ('topic', 'reply')),
    CONSTRAINT chk_forum_audience_mentions_audience
        CHECK (audience IN ('moderators')),
    CONSTRAINT fk_forum_audience_mentions_revision
        FOREIGN KEY (source_revision_id)
        REFERENCES forum_relation_revisions (revision_id)
        ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS forum_quotes (
    tenant_id UUID NOT NULL,
    source_kind VARCHAR(16) NOT NULL,
    source_id UUID NOT NULL,
    source_locale VARCHAR(32) NOT NULL,
    source_revision_id BIGINT NOT NULL,
    quoted_kind VARCHAR(16) NOT NULL,
    quoted_id UUID NOT NULL,
    quoted_revision_id BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (
        tenant_id,
        source_kind,
        source_id,
        source_locale,
        source_revision_id,
        quoted_kind,
        quoted_id,
        quoted_revision_id
    ),
    CONSTRAINT chk_forum_quotes_source_kind
        CHECK (source_kind IN ('topic', 'reply')),
    CONSTRAINT chk_forum_quotes_quoted_kind
        CHECK (quoted_kind IN ('topic', 'reply')),
    CONSTRAINT fk_forum_quotes_source_revision
        FOREIGN KEY (source_revision_id)
        REFERENCES forum_relation_revisions (revision_id)
        ON DELETE CASCADE,
    CONSTRAINT fk_forum_quotes_quoted_revision
        FOREIGN KEY (quoted_revision_id)
        REFERENCES forum_relation_revisions (revision_id)
        ON DELETE RESTRICT
);


CREATE TABLE forum_quote_content_snapshots (
    snapshot_id BIGSERIAL PRIMARY KEY,
    tenant_id UUID NOT NULL,
    target_kind VARCHAR(16) NOT NULL CHECK (target_kind IN ('topic', 'reply')),
    target_id UUID NOT NULL,
    locale VARCHAR(32) NOT NULL,
    title TEXT,
    body TEXT NOT NULL,
    content_event_sequence_no BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CHECK (
        (target_kind = 'topic' AND title IS NOT NULL)
        OR (target_kind = 'reply' AND title IS NULL)
    ),
    UNIQUE (tenant_id, target_kind, target_id, locale, snapshot_id),
    UNIQUE (tenant_id, snapshot_id),
    UNIQUE (tenant_id, content_event_sequence_no),
    FOREIGN KEY (tenant_id, content_event_sequence_no)
        REFERENCES forum_domain_events (tenant_id, sequence_no)
        ON DELETE RESTRICT
);

CREATE INDEX idx_forum_quote_content_snapshot_stream
    ON forum_quote_content_snapshots
        (tenant_id, target_kind, target_id, locale, snapshot_id DESC);

CREATE TABLE forum_quote_revision_content (
    tenant_id UUID NOT NULL,
    target_kind VARCHAR(16) NOT NULL CHECK (target_kind IN ('topic', 'reply')),
    target_id UUID NOT NULL,
    locale VARCHAR(32) NOT NULL,
    relation_revision_id BIGINT NOT NULL,
    snapshot_id BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (tenant_id, relation_revision_id),
    UNIQUE (tenant_id, target_kind, target_id, locale, relation_revision_id),
    FOREIGN KEY (tenant_id, target_kind, target_id, locale, relation_revision_id)
        REFERENCES forum_relation_revisions
            (tenant_id, target_kind, target_id, locale, revision_id)
        ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, target_kind, target_id, locale, snapshot_id)
        REFERENCES forum_quote_content_snapshots
            (tenant_id, target_kind, target_id, locale, snapshot_id)
        ON DELETE RESTRICT
);

CREATE INDEX idx_forum_quote_revision_content_snapshot
    ON forum_quote_revision_content (tenant_id, snapshot_id);

CREATE TABLE forum_quote_content_publications (
    tenant_id UUID NOT NULL,
    snapshot_id BIGINT NOT NULL,
    evidence_kind VARCHAR(24) NOT NULL
        CHECK (evidence_kind IN ('content_capture', 'status_transition')),
    evidence_event_sequence_no BIGINT NOT NULL,
    public_status VARCHAR(16) NOT NULL CHECK (public_status IN ('open', 'approved')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (tenant_id, snapshot_id),
    FOREIGN KEY (tenant_id, snapshot_id)
        REFERENCES forum_quote_content_snapshots (tenant_id, snapshot_id)
        ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, evidence_event_sequence_no)
        REFERENCES forum_domain_events (tenant_id, sequence_no)
        ON DELETE RESTRICT
);


CREATE OR REPLACE FUNCTION forum_validate_quote_content_snapshot_event()
RETURNS trigger AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM forum_domain_events event
        WHERE event.tenant_id = NEW.tenant_id
          AND event.sequence_no = NEW.content_event_sequence_no
          AND event.aggregate_type = NEW.target_kind
          AND event.aggregate_id = NEW.target_id
          AND event.payload->>'locale' = NEW.locale
          AND event.payload->'quote_content_snapshot' = 'true'::jsonb
          AND (
              (NEW.target_kind = 'topic'
               AND event.event_type = 'forum.topic.updated'
               AND event.payload->>'change_scope' = 'translation'
               AND EXISTS (
                   SELECT 1 FROM forum_topic_translations translation
                   JOIN forum_topics topic
                     ON topic.tenant_id = translation.tenant_id AND topic.id = translation.topic_id
                   WHERE translation.tenant_id = NEW.tenant_id
                     AND translation.topic_id = NEW.target_id AND translation.locale = NEW.locale
                     AND translation.title = NEW.title AND translation.body = NEW.body
                     AND topic.status = event.payload->>'capture_status'
                     AND topic.deleted_at IS NULL
               ))
              OR (NEW.target_kind = 'reply'
                  AND event.event_type = 'forum.reply.updated'
                  AND event.payload->>'change_scope' = 'body'
                  AND EXISTS (
                      SELECT 1 FROM forum_reply_bodies body
                      JOIN forum_replies reply
                        ON reply.tenant_id = body.tenant_id AND reply.id = body.reply_id
                      WHERE body.tenant_id = NEW.tenant_id
                        AND body.reply_id = NEW.target_id AND body.locale = NEW.locale
                        AND body.body = NEW.body
                        AND reply.status = event.payload->>'capture_status'
                        AND reply.deleted_at IS NULL
                  ))
          )
    ) THEN
        RAISE EXCEPTION 'forum quote content snapshot event mismatch';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION forum_validate_quote_content_publication()
RETURNS trigger AS $$
DECLARE
    target_kind text;
    target_id uuid;
    content_event_sequence_no bigint;
    event_aggregate_type text;
    event_aggregate_id uuid;
    evidence_event_type text;
    event_new_status text;
    event_old_status text;
    event_capture_status text;
BEGIN
    SELECT snapshot.target_kind, snapshot.target_id,
           snapshot.content_event_sequence_no
      INTO target_kind, target_id, content_event_sequence_no
    FROM forum_quote_content_snapshots snapshot
    WHERE snapshot.tenant_id = NEW.tenant_id AND snapshot.snapshot_id = NEW.snapshot_id;

    IF target_kind IS NULL
       OR (target_kind = 'topic' AND NEW.public_status <> 'open')
       OR (target_kind = 'reply' AND NEW.public_status <> 'approved')
    THEN
        RAISE EXCEPTION 'forum quote content publication status mismatch';
    END IF;

    SELECT event.aggregate_type, event.aggregate_id, event.event_type,
           event.payload->>'new_status', event.payload->>'old_status', event.payload->>'capture_status'
      INTO event_aggregate_type, event_aggregate_id, evidence_event_type,
           event_new_status, event_old_status, event_capture_status
    FROM forum_domain_events event
    WHERE event.tenant_id = NEW.tenant_id
      AND event.sequence_no = NEW.evidence_event_sequence_no;

    IF event_aggregate_type IS DISTINCT FROM target_kind
       OR event_aggregate_id IS DISTINCT FROM target_id
    THEN
        RAISE EXCEPTION 'forum quote content publication event target mismatch';
    END IF;

    IF NEW.evidence_kind = 'content_capture' THEN
        IF NEW.evidence_event_sequence_no <> content_event_sequence_no
           OR event_new_status IS NOT NULL
           OR event_capture_status IS DISTINCT FROM NEW.public_status
           OR (target_kind = 'topic' AND evidence_event_type <> 'forum.topic.updated')
           OR (target_kind = 'reply' AND evidence_event_type <> 'forum.reply.updated')
        THEN
            RAISE EXCEPTION 'forum quote content capture evidence mismatch';
        END IF;
    ELSIF NEW.evidence_kind = 'status_transition' THEN
        IF evidence_event_type IS DISTINCT FROM (CASE WHEN target_kind = 'topic'
            THEN 'forum.topic.status_changed' ELSE 'forum.reply.status_changed' END)
           OR event_new_status IS DISTINCT FROM NEW.public_status
           OR event_old_status IS NULL
           OR event_old_status = event_new_status
           OR NEW.evidence_event_sequence_no <= content_event_sequence_no
           OR EXISTS (
               SELECT 1 FROM forum_domain_events later
               WHERE later.tenant_id = NEW.tenant_id
                 AND later.aggregate_type = event_aggregate_type
                 AND later.aggregate_id = event_aggregate_id
                 AND later.event_type = evidence_event_type
                 AND later.sequence_no > NEW.evidence_event_sequence_no
           )
           OR EXISTS (
               SELECT 1 FROM forum_quote_content_snapshots newer
               JOIN forum_quote_content_snapshots pinned
                 ON pinned.tenant_id = NEW.tenant_id AND pinned.snapshot_id = NEW.snapshot_id
               WHERE newer.tenant_id = pinned.tenant_id
                 AND newer.target_kind = pinned.target_kind
                 AND newer.target_id = pinned.target_id
                 AND newer.locale = pinned.locale
                 AND newer.content_event_sequence_no > pinned.content_event_sequence_no
           )
           OR NOT EXISTS (
               SELECT 1 FROM forum_quote_content_snapshots pinned
               WHERE pinned.tenant_id = NEW.tenant_id AND pinned.snapshot_id = NEW.snapshot_id
                 AND (
                     (pinned.target_kind = 'topic' AND EXISTS (
                         SELECT 1 FROM forum_topic_translations translation
                         JOIN forum_topics topic
                           ON topic.tenant_id = translation.tenant_id AND topic.id = translation.topic_id
                         WHERE translation.tenant_id = pinned.tenant_id
                           AND translation.topic_id = pinned.target_id
                           AND translation.locale = pinned.locale
                           AND translation.title = pinned.title
                           AND translation.body = pinned.body
                           AND topic.status = NEW.public_status
                           AND topic.deleted_at IS NULL
                     ))
                     OR (pinned.target_kind = 'reply' AND EXISTS (
                         SELECT 1 FROM forum_reply_bodies body
                         JOIN forum_replies reply
                           ON reply.tenant_id = body.tenant_id AND reply.id = body.reply_id
                         WHERE body.tenant_id = pinned.tenant_id
                           AND body.reply_id = pinned.target_id
                           AND body.locale = pinned.locale
                           AND body.body = pinned.body
                           AND reply.status = NEW.public_status
                           AND reply.deleted_at IS NULL
                     ))
                 )
           )
        THEN
            RAISE EXCEPTION 'forum quote content publication transition mismatch';
        END IF;
    ELSE
        RAISE EXCEPTION 'forum quote content publication evidence kind is invalid';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION forum_reject_quote_content_mutation()
RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'forum quote content history is immutable';
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER forum_quote_content_snapshot_event_guard
BEFORE INSERT ON forum_quote_content_snapshots
FOR EACH ROW EXECUTE FUNCTION forum_validate_quote_content_snapshot_event();

CREATE TRIGGER forum_quote_content_snapshots_immutable_guard
BEFORE UPDATE OR DELETE ON forum_quote_content_snapshots
FOR EACH ROW EXECUTE FUNCTION forum_reject_quote_content_mutation();

CREATE TRIGGER forum_quote_revision_content_immutable_guard
BEFORE UPDATE OR DELETE ON forum_quote_revision_content
FOR EACH ROW EXECUTE FUNCTION forum_reject_quote_content_mutation();

CREATE TRIGGER forum_quote_content_publication_evidence_guard
BEFORE INSERT ON forum_quote_content_publications
FOR EACH ROW EXECUTE FUNCTION forum_validate_quote_content_publication();

CREATE TRIGGER forum_quote_content_publications_immutable_guard
BEFORE UPDATE OR DELETE ON forum_quote_content_publications
FOR EACH ROW EXECUTE FUNCTION forum_reject_quote_content_mutation();

CREATE OR REPLACE FUNCTION forum_validate_relation_revision_source()
RETURNS trigger AS $$
BEGIN
    IF NEW.target_kind = 'topic' THEN
        IF NOT EXISTS (
            SELECT 1
            FROM forum_topic_translations translation
            WHERE translation.tenant_id = NEW.tenant_id
              AND translation.topic_id = NEW.target_id
              AND translation.locale = NEW.locale
        ) THEN
            RAISE EXCEPTION 'forum relation revision topic source mismatch';
        END IF;
    ELSIF NEW.target_kind = 'reply' THEN
        IF NOT EXISTS (
            SELECT 1
            FROM forum_reply_bodies body
            WHERE body.tenant_id = NEW.tenant_id
              AND body.reply_id = NEW.target_id
              AND body.locale = NEW.locale
        ) THEN
            RAISE EXCEPTION 'forum relation revision reply source mismatch';
        END IF;
    ELSE
        RAISE EXCEPTION 'forum relation revision target kind is invalid';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION forum_reject_relation_update()
RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'forum relation projections are immutable';
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION forum_validate_relation_child_source()
RETURNS trigger AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM forum_relation_revisions revision
        WHERE revision.revision_id = NEW.source_revision_id
          AND revision.tenant_id = NEW.tenant_id
          AND revision.target_kind = NEW.source_kind
          AND revision.target_id = NEW.source_id
          AND revision.locale = NEW.source_locale
    ) THEN
        RAISE EXCEPTION 'forum relation child source mismatch';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION forum_validate_quote_target()
RETURNS trigger AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM forum_relation_revisions revision
        JOIN forum_quote_revision_content mapping
          ON mapping.tenant_id = revision.tenant_id
         AND mapping.relation_revision_id = revision.revision_id
        JOIN forum_quote_content_publications publication
          ON publication.tenant_id = mapping.tenant_id
         AND publication.snapshot_id = mapping.snapshot_id
        WHERE revision.revision_id = NEW.quoted_revision_id
          AND revision.tenant_id = NEW.tenant_id
          AND revision.target_kind = NEW.quoted_kind
          AND revision.target_id = NEW.quoted_id
    ) THEN
        RAISE EXCEPTION 'forum quote target has no published content snapshot';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS forum_relation_revision_source_guard
    ON forum_relation_revisions;
CREATE TRIGGER forum_relation_revision_source_guard
BEFORE INSERT ON forum_relation_revisions
FOR EACH ROW
EXECUTE FUNCTION forum_validate_relation_revision_source();

DROP TRIGGER IF EXISTS forum_relation_revision_immutable_guard
    ON forum_relation_revisions;
CREATE TRIGGER forum_relation_revision_immutable_guard
BEFORE UPDATE ON forum_relation_revisions
FOR EACH ROW
EXECUTE FUNCTION forum_reject_relation_update();

DROP TRIGGER IF EXISTS forum_user_mentions_source_guard
    ON forum_user_mentions;
CREATE TRIGGER forum_user_mentions_source_guard
BEFORE INSERT ON forum_user_mentions
FOR EACH ROW
EXECUTE FUNCTION forum_validate_relation_child_source();

DROP TRIGGER IF EXISTS forum_user_mentions_immutable_guard
    ON forum_user_mentions;
CREATE TRIGGER forum_user_mentions_immutable_guard
BEFORE UPDATE ON forum_user_mentions
FOR EACH ROW
EXECUTE FUNCTION forum_reject_relation_update();

DROP TRIGGER IF EXISTS forum_audience_mentions_source_guard
    ON forum_audience_mentions;
CREATE TRIGGER forum_audience_mentions_source_guard
BEFORE INSERT ON forum_audience_mentions
FOR EACH ROW
EXECUTE FUNCTION forum_validate_relation_child_source();

DROP TRIGGER IF EXISTS forum_audience_mentions_immutable_guard
    ON forum_audience_mentions;
CREATE TRIGGER forum_audience_mentions_immutable_guard
BEFORE UPDATE ON forum_audience_mentions
FOR EACH ROW
EXECUTE FUNCTION forum_reject_relation_update();

DROP TRIGGER IF EXISTS forum_quotes_source_guard ON forum_quotes;
CREATE TRIGGER forum_quotes_source_guard
BEFORE INSERT ON forum_quotes
FOR EACH ROW
EXECUTE FUNCTION forum_validate_relation_child_source();

DROP TRIGGER IF EXISTS forum_quotes_target_guard ON forum_quotes;
CREATE TRIGGER forum_quotes_target_guard
BEFORE INSERT ON forum_quotes
FOR EACH ROW
EXECUTE FUNCTION forum_validate_quote_target();

DROP TRIGGER IF EXISTS forum_quotes_immutable_guard ON forum_quotes;
CREATE TRIGGER forum_quotes_immutable_guard
BEFORE UPDATE ON forum_quotes
FOR EACH ROW
EXECUTE FUNCTION forum_reject_relation_update();
"#,
        )
        .await?;
    Ok(())
}

async fn down_postgres(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .get_connection()
        .execute_unprepared(
            r#"
DROP TRIGGER IF EXISTS forum_quotes_immutable_guard ON forum_quotes;
DROP TRIGGER IF EXISTS forum_quotes_target_guard ON forum_quotes;
DROP TRIGGER IF EXISTS forum_quotes_source_guard ON forum_quotes;
DROP TRIGGER IF EXISTS forum_audience_mentions_immutable_guard ON forum_audience_mentions;
DROP TRIGGER IF EXISTS forum_audience_mentions_source_guard ON forum_audience_mentions;
DROP TRIGGER IF EXISTS forum_user_mentions_immutable_guard ON forum_user_mentions;
DROP TRIGGER IF EXISTS forum_user_mentions_source_guard ON forum_user_mentions;
DROP TRIGGER IF EXISTS forum_relation_revision_immutable_guard ON forum_relation_revisions;
DROP TRIGGER IF EXISTS forum_relation_revision_source_guard ON forum_relation_revisions;
DROP TRIGGER IF EXISTS forum_quote_content_publications_immutable_guard ON forum_quote_content_publications;
DROP TRIGGER IF EXISTS forum_quote_content_publication_evidence_guard ON forum_quote_content_publications;
DROP TRIGGER IF EXISTS forum_quote_revision_content_immutable_guard ON forum_quote_revision_content;
DROP TRIGGER IF EXISTS forum_quote_content_snapshots_immutable_guard ON forum_quote_content_snapshots;
DROP TRIGGER IF EXISTS forum_quote_content_snapshot_event_guard ON forum_quote_content_snapshots;
DROP FUNCTION IF EXISTS forum_reject_quote_content_mutation();
DROP FUNCTION IF EXISTS forum_validate_quote_content_publication();
DROP FUNCTION IF EXISTS forum_validate_quote_content_snapshot_event();
DROP FUNCTION IF EXISTS forum_validate_quote_target();
DROP FUNCTION IF EXISTS forum_validate_relation_child_source();
DROP FUNCTION IF EXISTS forum_reject_relation_update();
DROP FUNCTION IF EXISTS forum_validate_relation_revision_source();
DROP TABLE IF EXISTS forum_quote_content_publications;
DROP TABLE IF EXISTS forum_quote_revision_content;
DROP TABLE IF EXISTS forum_quote_content_snapshots;
DROP TABLE IF EXISTS forum_quotes;
DROP TABLE IF EXISTS forum_audience_mentions;
DROP TABLE IF EXISTS forum_user_mentions;
DROP TABLE IF EXISTS forum_relation_revisions;
"#,
        )
        .await?;
    Ok(())
}

async fn up_sqlite(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let connection = manager.get_connection();
    for statement in [
        r#"CREATE TABLE IF NOT EXISTS forum_relation_revisions (
            revision_id INTEGER PRIMARY KEY AUTOINCREMENT,
            tenant_id TEXT NOT NULL,
            target_kind TEXT NOT NULL CHECK (target_kind IN ('topic', 'reply')),
            target_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            projection_fingerprint TEXT NOT NULL
                CHECK (projection_fingerprint = 'unmaterialized' OR length(projection_fingerprint) = 64),
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE (tenant_id, target_kind, target_id, locale, revision_id),
            UNIQUE (tenant_id, target_kind, target_id, revision_id)
        )"#,
        r#"CREATE INDEX IF NOT EXISTS idx_forum_relation_revision_stream
            ON forum_relation_revisions
                (tenant_id, target_kind, target_id, locale, revision_id DESC)"#,
        r#"CREATE TABLE IF NOT EXISTS forum_user_mentions (
            tenant_id TEXT NOT NULL,
            source_kind TEXT NOT NULL CHECK (source_kind IN ('topic', 'reply')),
            source_id TEXT NOT NULL,
            source_locale TEXT NOT NULL,
            source_revision_id INTEGER NOT NULL,
            mentioned_user_id TEXT NOT NULL,
            handle_snapshot TEXT NOT NULL CHECK (length(handle_snapshot) BETWEEN 3 AND 32),
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (
                tenant_id, source_kind, source_id, source_locale,
                source_revision_id, mentioned_user_id
            ),
            FOREIGN KEY (source_revision_id)
                REFERENCES forum_relation_revisions (revision_id)
                ON DELETE CASCADE
        )"#,
        r#"CREATE TABLE IF NOT EXISTS forum_audience_mentions (
            tenant_id TEXT NOT NULL,
            source_kind TEXT NOT NULL CHECK (source_kind IN ('topic', 'reply')),
            source_id TEXT NOT NULL,
            source_locale TEXT NOT NULL,
            source_revision_id INTEGER NOT NULL,
            audience TEXT NOT NULL CHECK (audience IN ('moderators')),
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (
                tenant_id, source_kind, source_id, source_locale,
                source_revision_id, audience
            ),
            FOREIGN KEY (source_revision_id)
                REFERENCES forum_relation_revisions (revision_id)
                ON DELETE CASCADE
        )"#,
        r#"CREATE TABLE IF NOT EXISTS forum_quotes (
            tenant_id TEXT NOT NULL,
            source_kind TEXT NOT NULL CHECK (source_kind IN ('topic', 'reply')),
            source_id TEXT NOT NULL,
            source_locale TEXT NOT NULL,
            source_revision_id INTEGER NOT NULL,
            quoted_kind TEXT NOT NULL CHECK (quoted_kind IN ('topic', 'reply')),
            quoted_id TEXT NOT NULL,
            quoted_revision_id INTEGER NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (
                tenant_id, source_kind, source_id, source_locale,
                source_revision_id, quoted_kind, quoted_id, quoted_revision_id
            ),
            FOREIGN KEY (source_revision_id)
                REFERENCES forum_relation_revisions (revision_id)
                ON DELETE CASCADE,
            FOREIGN KEY (quoted_revision_id)
                REFERENCES forum_relation_revisions (revision_id)
                ON DELETE RESTRICT
        )"#,
        "DROP TRIGGER IF EXISTS forum_relation_revision_source_guard",

        r#"CREATE TABLE forum_quote_content_snapshots (
            snapshot_id INTEGER PRIMARY KEY AUTOINCREMENT,
            tenant_id TEXT NOT NULL,
            target_kind TEXT NOT NULL CHECK (target_kind IN ('topic', 'reply')),
            target_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            title TEXT,
            body TEXT NOT NULL,
            content_event_sequence_no INTEGER NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            CHECK ((target_kind = 'topic' AND title IS NOT NULL)
                OR (target_kind = 'reply' AND title IS NULL)),
            UNIQUE (tenant_id, target_kind, target_id, locale, snapshot_id),
            UNIQUE (tenant_id, snapshot_id),
            UNIQUE (tenant_id, content_event_sequence_no),
            FOREIGN KEY (tenant_id, content_event_sequence_no)
                REFERENCES forum_domain_events (tenant_id, sequence_no)
                ON DELETE RESTRICT
        )"#,
        r#"CREATE INDEX idx_forum_quote_content_snapshot_stream
            ON forum_quote_content_snapshots
                (tenant_id, target_kind, target_id, locale, snapshot_id DESC)"#,
        r#"CREATE TABLE forum_quote_revision_content (
            tenant_id TEXT NOT NULL,
            target_kind TEXT NOT NULL CHECK (target_kind IN ('topic', 'reply')),
            target_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            relation_revision_id INTEGER NOT NULL,
            snapshot_id INTEGER NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (tenant_id, relation_revision_id),
            UNIQUE (tenant_id, target_kind, target_id, locale, relation_revision_id),
            FOREIGN KEY (tenant_id, target_kind, target_id, locale, relation_revision_id)
                REFERENCES forum_relation_revisions
                    (tenant_id, target_kind, target_id, locale, revision_id)
                ON DELETE RESTRICT,
            FOREIGN KEY (tenant_id, target_kind, target_id, locale, snapshot_id)
                REFERENCES forum_quote_content_snapshots
                    (tenant_id, target_kind, target_id, locale, snapshot_id)
                ON DELETE RESTRICT
        ) WITHOUT ROWID"#,
        r#"CREATE INDEX idx_forum_quote_revision_content_snapshot
            ON forum_quote_revision_content (tenant_id, snapshot_id)"#,
        r#"CREATE TABLE forum_quote_content_publications (
            tenant_id TEXT NOT NULL,
            snapshot_id INTEGER NOT NULL,
            evidence_kind TEXT NOT NULL CHECK (evidence_kind IN ('content_capture', 'status_transition')),
            evidence_event_sequence_no INTEGER NOT NULL,
            public_status TEXT NOT NULL CHECK (public_status IN ('open', 'approved')),
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (tenant_id, snapshot_id),
            FOREIGN KEY (tenant_id, snapshot_id)
                REFERENCES forum_quote_content_snapshots (tenant_id, snapshot_id)
                ON DELETE RESTRICT,
            FOREIGN KEY (tenant_id, evidence_event_sequence_no)
                REFERENCES forum_domain_events (tenant_id, sequence_no)
                ON DELETE RESTRICT
        ) WITHOUT ROWID"#,

        // REPLACE may delete conflicting rows without firing DELETE triggers
        // when SQLite recursive_triggers is disabled. Guard the insert itself.
        r#"CREATE TRIGGER forum_quote_content_snapshot_insert_once
            BEFORE INSERT ON forum_quote_content_snapshots
            FOR EACH ROW
            WHEN EXISTS (
                SELECT 1 FROM forum_quote_content_snapshots existing
                WHERE existing.snapshot_id = NEW.snapshot_id
                   OR (existing.tenant_id = NEW.tenant_id
                       AND existing.content_event_sequence_no = NEW.content_event_sequence_no)
            )
            BEGIN SELECT RAISE(ABORT, 'forum quote content history is immutable'); END"#,
        r#"CREATE TRIGGER forum_quote_revision_content_insert_once
            BEFORE INSERT ON forum_quote_revision_content
            FOR EACH ROW
            WHEN EXISTS (
                SELECT 1 FROM forum_quote_revision_content existing
                WHERE existing.tenant_id = NEW.tenant_id
                   AND existing.relation_revision_id = NEW.relation_revision_id
            )
            BEGIN SELECT RAISE(ABORT, 'forum quote content history is immutable'); END"#,
        r#"CREATE TRIGGER forum_quote_content_publication_insert_once
            BEFORE INSERT ON forum_quote_content_publications
            FOR EACH ROW
            WHEN EXISTS (
                SELECT 1 FROM forum_quote_content_publications existing
                WHERE existing.tenant_id = NEW.tenant_id
                   AND existing.snapshot_id = NEW.snapshot_id
            )
            BEGIN SELECT RAISE(ABORT, 'forum quote content history is immutable'); END"#,
        "DROP TRIGGER IF EXISTS forum_quote_content_snapshot_event_guard",
        r#"CREATE TRIGGER forum_quote_content_snapshot_event_guard
            BEFORE INSERT ON forum_quote_content_snapshots
            FOR EACH ROW
            WHEN NOT EXISTS (
                SELECT 1 FROM forum_domain_events event
                WHERE event.tenant_id = NEW.tenant_id
                  AND event.sequence_no = NEW.content_event_sequence_no
                  AND event.aggregate_type = NEW.target_kind
                  AND event.aggregate_id = NEW.target_id
                  AND json_extract(event.payload, '$.locale') = NEW.locale
                  AND json_extract(event.payload, '$.quote_content_snapshot') = 1
                  AND (
                      (NEW.target_kind = 'topic'
                       AND event.event_type = 'forum.topic.updated'
                       AND json_extract(event.payload, '$.change_scope') = 'translation'
                       AND EXISTS (
                           SELECT 1 FROM forum_topic_translations translation
                           JOIN forum_topics topic
                             ON topic.tenant_id = translation.tenant_id AND topic.id = translation.topic_id
                           WHERE translation.tenant_id = NEW.tenant_id
                             AND translation.topic_id = NEW.target_id AND translation.locale = NEW.locale
                             AND translation.title = NEW.title AND translation.body = NEW.body
                             AND topic.status = json_extract(event.payload, '$.capture_status')
                             AND topic.deleted_at IS NULL
                       ))
                      OR (NEW.target_kind = 'reply'
                          AND event.event_type = 'forum.reply.updated'
                          AND json_extract(event.payload, '$.change_scope') = 'body'
                          AND EXISTS (
                              SELECT 1 FROM forum_reply_bodies body
                              JOIN forum_replies reply
                                ON reply.tenant_id = body.tenant_id AND reply.id = body.reply_id
                              WHERE body.tenant_id = NEW.tenant_id
                                AND body.reply_id = NEW.target_id AND body.locale = NEW.locale
                                AND body.body = NEW.body
                                AND reply.status = json_extract(event.payload, '$.capture_status')
                                AND reply.deleted_at IS NULL
                          ))
                  )
            )
            BEGIN SELECT RAISE(ABORT, 'forum quote content snapshot event mismatch'); END"#,
        "DROP TRIGGER IF EXISTS forum_quote_content_snapshots_immutable_update_guard",
        r#"CREATE TRIGGER forum_quote_content_snapshots_immutable_update_guard
            BEFORE UPDATE ON forum_quote_content_snapshots
            FOR EACH ROW
            BEGIN SELECT RAISE(ABORT, 'forum quote content history is immutable'); END"#,
        "DROP TRIGGER IF EXISTS forum_quote_content_snapshots_immutable_delete_guard",
        r#"CREATE TRIGGER forum_quote_content_snapshots_immutable_delete_guard
            BEFORE DELETE ON forum_quote_content_snapshots
            FOR EACH ROW
            BEGIN SELECT RAISE(ABORT, 'forum quote content history is immutable'); END"#,
        "DROP TRIGGER IF EXISTS forum_quote_revision_content_immutable_update_guard",
        r#"CREATE TRIGGER forum_quote_revision_content_immutable_update_guard
            BEFORE UPDATE ON forum_quote_revision_content
            FOR EACH ROW
            BEGIN SELECT RAISE(ABORT, 'forum quote content history is immutable'); END"#,
        "DROP TRIGGER IF EXISTS forum_quote_revision_content_immutable_delete_guard",
        r#"CREATE TRIGGER forum_quote_revision_content_immutable_delete_guard
            BEFORE DELETE ON forum_quote_revision_content
            FOR EACH ROW
            BEGIN SELECT RAISE(ABORT, 'forum quote content history is immutable'); END"#,
        "DROP TRIGGER IF EXISTS forum_quote_content_publication_evidence_guard",
        r#"CREATE TRIGGER forum_quote_content_publication_evidence_guard
            BEFORE INSERT ON forum_quote_content_publications
            FOR EACH ROW
            WHEN NOT EXISTS (
                SELECT 1
                FROM forum_quote_content_snapshots snapshot
                JOIN forum_domain_events event
                  ON event.tenant_id = NEW.tenant_id
                 AND event.sequence_no = NEW.evidence_event_sequence_no
                WHERE snapshot.tenant_id = NEW.tenant_id
                  AND snapshot.snapshot_id = NEW.snapshot_id
                  AND NEW.public_status = CASE WHEN snapshot.target_kind = 'topic'
                      THEN 'open' ELSE 'approved' END
                  AND event.aggregate_type = snapshot.target_kind
                  AND event.aggregate_id = snapshot.target_id
                  AND (
                      (NEW.evidence_kind = 'content_capture'
                       AND NEW.evidence_event_sequence_no = snapshot.content_event_sequence_no
                       AND json_extract(event.payload, '$.capture_status') = NEW.public_status
                       AND json_extract(event.payload, '$.new_status') IS NULL
                       AND event.event_type = CASE WHEN snapshot.target_kind = 'topic'
                           THEN 'forum.topic.updated' ELSE 'forum.reply.updated' END)
                      OR
                      (NEW.evidence_kind = 'status_transition'
                       AND event.event_type = CASE WHEN snapshot.target_kind = 'topic'
                           THEN 'forum.topic.status_changed' ELSE 'forum.reply.status_changed' END
                       AND json_extract(event.payload, '$.new_status') = NEW.public_status
                       AND json_extract(event.payload, '$.old_status') IS NOT NULL
                       AND json_extract(event.payload, '$.old_status') <> NEW.public_status
                       AND NEW.evidence_event_sequence_no > snapshot.content_event_sequence_no
                       AND NOT EXISTS (
                           SELECT 1 FROM forum_domain_events later
                           WHERE later.tenant_id = event.tenant_id
                             AND later.aggregate_type = event.aggregate_type
                             AND later.aggregate_id = event.aggregate_id
                             AND later.event_type = event.event_type
                             AND later.sequence_no > event.sequence_no
                       )
                       AND NOT EXISTS (
                           SELECT 1 FROM forum_quote_content_snapshots newer
                           WHERE newer.tenant_id = snapshot.tenant_id
                             AND newer.target_kind = snapshot.target_kind
                             AND newer.target_id = snapshot.target_id
                             AND newer.locale = snapshot.locale
                             AND newer.content_event_sequence_no > snapshot.content_event_sequence_no
                       )
                       AND (
                           (snapshot.target_kind = 'topic' AND EXISTS (
                               SELECT 1 FROM forum_topic_translations translation
                               JOIN forum_topics topic
                                 ON topic.tenant_id = translation.tenant_id AND topic.id = translation.topic_id
                               WHERE translation.tenant_id = snapshot.tenant_id
                                 AND translation.topic_id = snapshot.target_id
                                 AND translation.locale = snapshot.locale
                                 AND translation.title = snapshot.title
                                 AND translation.body = snapshot.body
                                 AND topic.status = NEW.public_status
                                 AND topic.deleted_at IS NULL
                           ))
                           OR (snapshot.target_kind = 'reply' AND EXISTS (
                               SELECT 1 FROM forum_reply_bodies body
                               JOIN forum_replies reply
                                 ON reply.tenant_id = body.tenant_id AND reply.id = body.reply_id
                               WHERE body.tenant_id = snapshot.tenant_id
                                 AND body.reply_id = snapshot.target_id
                                 AND body.locale = snapshot.locale
                                 AND body.body = snapshot.body
                                 AND reply.status = NEW.public_status
                                 AND reply.deleted_at IS NULL
                           ))
                       ))
                  )
            )
            BEGIN SELECT RAISE(ABORT, 'forum quote content publication evidence mismatch'); END"#,
        "DROP TRIGGER IF EXISTS forum_quote_content_publications_immutable_update_guard",
        r#"CREATE TRIGGER forum_quote_content_publications_immutable_update_guard
            BEFORE UPDATE ON forum_quote_content_publications
            FOR EACH ROW
            BEGIN SELECT RAISE(ABORT, 'forum quote content history is immutable'); END"#,
        "DROP TRIGGER IF EXISTS forum_quote_content_publications_immutable_delete_guard",
        r#"CREATE TRIGGER forum_quote_content_publications_immutable_delete_guard
            BEFORE DELETE ON forum_quote_content_publications
            FOR EACH ROW
            BEGIN SELECT RAISE(ABORT, 'forum quote content history is immutable'); END"#,
        r#"CREATE TRIGGER forum_relation_revision_source_guard
            BEFORE INSERT ON forum_relation_revisions
            FOR EACH ROW
            WHEN (
                NEW.target_kind = 'topic'
                AND NOT EXISTS (
                    SELECT 1 FROM forum_topic_translations translation
                    WHERE translation.tenant_id = NEW.tenant_id
                      AND translation.topic_id = NEW.target_id
                      AND translation.locale = NEW.locale
                )
            ) OR (
                NEW.target_kind = 'reply'
                AND NOT EXISTS (
                    SELECT 1 FROM forum_reply_bodies body
                    WHERE body.tenant_id = NEW.tenant_id
                      AND body.reply_id = NEW.target_id
                      AND body.locale = NEW.locale
                )
            )
            BEGIN
                SELECT RAISE(ABORT, 'forum relation revision source mismatch');
            END"#,
        "DROP TRIGGER IF EXISTS forum_relation_revision_immutable_guard",
        r#"CREATE TRIGGER forum_relation_revision_immutable_guard
            BEFORE UPDATE ON forum_relation_revisions
            FOR EACH ROW
            BEGIN
                SELECT RAISE(ABORT, 'forum relation projections are immutable');
            END"#,
        "DROP TRIGGER IF EXISTS forum_user_mentions_source_guard",
        r#"CREATE TRIGGER forum_user_mentions_source_guard
            BEFORE INSERT ON forum_user_mentions
            FOR EACH ROW
            WHEN NOT EXISTS (
                SELECT 1 FROM forum_relation_revisions revision
                WHERE revision.revision_id = NEW.source_revision_id
                  AND revision.tenant_id = NEW.tenant_id
                  AND revision.target_kind = NEW.source_kind
                  AND revision.target_id = NEW.source_id
                  AND revision.locale = NEW.source_locale
            )
            BEGIN
                SELECT RAISE(ABORT, 'forum relation child source mismatch');
            END"#,
        "DROP TRIGGER IF EXISTS forum_user_mentions_immutable_guard",
        r#"CREATE TRIGGER forum_user_mentions_immutable_guard
            BEFORE UPDATE ON forum_user_mentions
            FOR EACH ROW
            BEGIN
                SELECT RAISE(ABORT, 'forum relation projections are immutable');
            END"#,
        "DROP TRIGGER IF EXISTS forum_audience_mentions_source_guard",
        r#"CREATE TRIGGER forum_audience_mentions_source_guard
            BEFORE INSERT ON forum_audience_mentions
            FOR EACH ROW
            WHEN NOT EXISTS (
                SELECT 1 FROM forum_relation_revisions revision
                WHERE revision.revision_id = NEW.source_revision_id
                  AND revision.tenant_id = NEW.tenant_id
                  AND revision.target_kind = NEW.source_kind
                  AND revision.target_id = NEW.source_id
                  AND revision.locale = NEW.source_locale
            )
            BEGIN
                SELECT RAISE(ABORT, 'forum relation child source mismatch');
            END"#,
        "DROP TRIGGER IF EXISTS forum_audience_mentions_immutable_guard",
        r#"CREATE TRIGGER forum_audience_mentions_immutable_guard
            BEFORE UPDATE ON forum_audience_mentions
            FOR EACH ROW
            BEGIN
                SELECT RAISE(ABORT, 'forum relation projections are immutable');
            END"#,
        "DROP TRIGGER IF EXISTS forum_quotes_source_guard",
        r#"CREATE TRIGGER forum_quotes_source_guard
            BEFORE INSERT ON forum_quotes
            FOR EACH ROW
            WHEN NOT EXISTS (
                SELECT 1 FROM forum_relation_revisions revision
                WHERE revision.revision_id = NEW.source_revision_id
                  AND revision.tenant_id = NEW.tenant_id
                  AND revision.target_kind = NEW.source_kind
                  AND revision.target_id = NEW.source_id
                  AND revision.locale = NEW.source_locale
            )
            BEGIN
                SELECT RAISE(ABORT, 'forum relation child source mismatch');
            END"#,
        "DROP TRIGGER IF EXISTS forum_quotes_target_guard",
        r#"CREATE TRIGGER forum_quotes_target_guard
            BEFORE INSERT ON forum_quotes
            FOR EACH ROW
            WHEN NOT EXISTS (
                SELECT 1
                FROM forum_relation_revisions revision
                JOIN forum_quote_revision_content mapping
                  ON mapping.tenant_id = revision.tenant_id
                 AND mapping.relation_revision_id = revision.revision_id
                JOIN forum_quote_content_publications publication
                  ON publication.tenant_id = mapping.tenant_id
                 AND publication.snapshot_id = mapping.snapshot_id
                WHERE revision.revision_id = NEW.quoted_revision_id
                  AND revision.tenant_id = NEW.tenant_id
                  AND revision.target_kind = NEW.quoted_kind
                  AND revision.target_id = NEW.quoted_id
            )
            BEGIN
                SELECT RAISE(ABORT, 'forum quote target has no published content snapshot');
            END"#,
        "DROP TRIGGER IF EXISTS forum_quotes_immutable_guard",
        r#"CREATE TRIGGER forum_quotes_immutable_guard
            BEFORE UPDATE ON forum_quotes
            FOR EACH ROW
            BEGIN
                SELECT RAISE(ABORT, 'forum relation projections are immutable');
            END"#,
    ] {
        connection.execute_unprepared(statement).await?;
    }
    Ok(())
}

async fn down_sqlite(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let connection = manager.get_connection();
    for statement in [
        "DROP TRIGGER IF EXISTS forum_quote_content_snapshot_insert_once",
        "DROP TRIGGER IF EXISTS forum_quote_revision_content_insert_once",
        "DROP TRIGGER IF EXISTS forum_quote_content_publication_insert_once",
        "DROP TRIGGER IF EXISTS forum_quote_content_publications_immutable_delete_guard",
        "DROP TRIGGER IF EXISTS forum_quote_content_publications_immutable_update_guard",
        "DROP TRIGGER IF EXISTS forum_quote_content_publication_evidence_guard",
        "DROP TRIGGER IF EXISTS forum_quote_revision_content_immutable_delete_guard",
        "DROP TRIGGER IF EXISTS forum_quote_revision_content_immutable_update_guard",
        "DROP TRIGGER IF EXISTS forum_quote_content_snapshots_immutable_delete_guard",
        "DROP TRIGGER IF EXISTS forum_quote_content_snapshots_immutable_update_guard",
        "DROP TRIGGER IF EXISTS forum_quote_content_snapshot_event_guard",
        "DROP TRIGGER IF EXISTS forum_quotes_immutable_guard",
        "DROP TRIGGER IF EXISTS forum_quotes_target_guard",
        "DROP TRIGGER IF EXISTS forum_quotes_source_guard",
        "DROP TRIGGER IF EXISTS forum_audience_mentions_immutable_guard",
        "DROP TRIGGER IF EXISTS forum_audience_mentions_source_guard",
        "DROP TRIGGER IF EXISTS forum_user_mentions_immutable_guard",
        "DROP TRIGGER IF EXISTS forum_user_mentions_source_guard",
        "DROP TRIGGER IF EXISTS forum_relation_revision_immutable_guard",
        "DROP TRIGGER IF EXISTS forum_relation_revision_source_guard",
        "DROP TABLE IF EXISTS forum_quote_content_publications",
        "DROP TABLE IF EXISTS forum_quote_revision_content",
        "DROP TABLE IF EXISTS forum_quote_content_snapshots",
        "DROP TABLE IF EXISTS forum_quotes",
        "DROP TABLE IF EXISTS forum_audience_mentions",
        "DROP TABLE IF EXISTS forum_user_mentions",
        "DROP TABLE IF EXISTS forum_relation_revisions",
    ] {
        connection.execute_unprepared(statement).await?;
    }
    Ok(())
}
