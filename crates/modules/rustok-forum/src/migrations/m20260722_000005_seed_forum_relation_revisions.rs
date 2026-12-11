use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

/// Installs the initial quote-content capture path. No historical cutover is
/// performed: this repository has no deployed project databases.
#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                ensure_initial_quote_schema_is_empty(manager).await?;
                up_postgres(manager).await
            }
            DatabaseBackend::Sqlite => {
                ensure_initial_quote_schema_is_empty(manager).await?;
                up_sqlite(manager).await
            }
            backend => Err(DbErr::Custom(format!(
                "rustok-forum quote content snapshot setup does not support {backend:?}"
            ))),
        }
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => down_postgres(manager).await,
            DatabaseBackend::Sqlite => down_sqlite(manager).await,
            backend => Err(DbErr::Custom(format!(
                "rustok-forum quote content snapshot rollback does not support {backend:?}"
            ))),
        }
    }
}

// This is an initial-schema step, not a reconstruction of historical content.
async fn ensure_initial_quote_schema_is_empty(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let backend = manager.get_database_backend();
    let row = manager
        .get_connection()
        .query_one_raw(Statement::from_string(
            backend,
            "SELECT COUNT(*) AS existing_count FROM (
                SELECT 1 WHERE EXISTS (SELECT 1 FROM forum_topic_translations)
                    OR EXISTS (SELECT 1 FROM forum_reply_bodies)
                    OR EXISTS (SELECT 1 FROM forum_relation_revisions)
                    OR EXISTS (SELECT 1 FROM forum_quote_content_snapshots)
            ) existing_content",
        ))
        .await?
        .ok_or_else(|| DbErr::Custom("forum quote schema preflight returned no row".into()))?;
    if row.try_get::<i64>("", "existing_count")? != 0 {
        return Err(DbErr::Custom(
            "forum quote content capture requires an empty initial schema; historical backfill is unsupported".into(),
        ));
    }
    Ok(())
}

pub(super) async fn ensure_no_quote_content_snapshots(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let backend = manager.get_database_backend();
    let row = manager
        .get_connection()
        .query_one_raw(Statement::from_string(
            backend,
            "SELECT COUNT(*) AS snapshot_count FROM forum_quote_content_snapshots",
        ))
        .await?;
    let count = match row {
        Some(row) => row.try_get::<i64>("", "snapshot_count")?,
        None => {
            return Err(DbErr::Custom(
                "forum quote snapshot rollback preflight returned no row".into(),
            ));
        }
    };
    if count > 0 {
        return Err(DbErr::Custom(
            "forum quote content history is append-only; rollback is refused after the first snapshot".to_string()
        ));
    }
    Ok(())
}

const POSTGRES_UP: &str = r#"
CREATE OR REPLACE FUNCTION forum_map_relation_revision_quote_content()
RETURNS trigger AS $$
DECLARE
    snapshot_id bigint;
    previous_revision_id bigint;
BEGIN
    SELECT current.snapshot_id INTO snapshot_id
    FROM forum_quote_content_snapshots current
    WHERE current.tenant_id = NEW.tenant_id
      AND current.target_kind = NEW.target_kind
      AND current.target_id = NEW.target_id
      AND current.locale = NEW.locale
    ORDER BY current.snapshot_id DESC LIMIT 1;

    IF snapshot_id IS NULL THEN
        RAISE EXCEPTION 'forum relation revision has no quote content snapshot';
    END IF;

    INSERT INTO forum_quote_revision_content
        (tenant_id, target_kind, target_id, locale, relation_revision_id, snapshot_id)
    VALUES
        (NEW.tenant_id, NEW.target_kind, NEW.target_id, NEW.locale, NEW.revision_id, snapshot_id);

    IF NEW.projection_fingerprint = 'unmaterialized' THEN
        SELECT previous.revision_id INTO previous_revision_id
        FROM forum_relation_revisions previous
        WHERE previous.tenant_id = NEW.tenant_id
          AND previous.target_kind = NEW.target_kind
          AND previous.target_id = NEW.target_id
          AND previous.locale = NEW.locale
          AND previous.revision_id < NEW.revision_id
        ORDER BY previous.revision_id DESC LIMIT 1;

        IF previous_revision_id IS NOT NULL THEN
            INSERT INTO forum_user_mentions
                (tenant_id, source_kind, source_id, source_locale, source_revision_id,
                 mentioned_user_id, handle_snapshot, created_at)
            SELECT NEW.tenant_id, NEW.target_kind, NEW.target_id, NEW.locale,
                   NEW.revision_id, old.mentioned_user_id, old.handle_snapshot, old.created_at
            FROM forum_user_mentions old
            WHERE old.tenant_id = NEW.tenant_id
              AND old.source_revision_id = previous_revision_id;

            INSERT INTO forum_audience_mentions
                (tenant_id, source_kind, source_id, source_locale, source_revision_id,
                 audience, created_at)
            SELECT NEW.tenant_id, NEW.target_kind, NEW.target_id, NEW.locale,
                   NEW.revision_id, old.audience, old.created_at
            FROM forum_audience_mentions old
            WHERE old.tenant_id = NEW.tenant_id
              AND old.source_revision_id = previous_revision_id;

            INSERT INTO forum_quotes
                (tenant_id, source_kind, source_id, source_locale, source_revision_id,
                 quoted_kind, quoted_id, quoted_revision_id, created_at)
            SELECT NEW.tenant_id, NEW.target_kind, NEW.target_id, NEW.locale,
                   NEW.revision_id, old.quoted_kind, old.quoted_id,
                   old.quoted_revision_id, old.created_at
            FROM forum_quotes old
            WHERE old.tenant_id = NEW.tenant_id
              AND old.source_revision_id = previous_revision_id;
        END IF;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER forum_relation_revision_quote_content_map
AFTER INSERT ON forum_relation_revisions
FOR EACH ROW EXECUTE FUNCTION forum_map_relation_revision_quote_content();

CREATE OR REPLACE FUNCTION forum_capture_topic_quote_content()
RETURNS trigger AS $$
DECLARE
    event_sequence_no bigint;
    content_changed boolean;
    topic_status text;
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM 1 FROM forum_topics
        WHERE tenant_id = OLD.tenant_id AND id = OLD.topic_id
        FOR NO KEY UPDATE;
        RETURN OLD;
    END IF;
    IF TG_OP = 'UPDATE' THEN
        IF ROW(OLD.tenant_id, OLD.topic_id, OLD.locale) IS DISTINCT FROM
           ROW(NEW.tenant_id, NEW.topic_id, NEW.locale) THEN
            RAISE EXCEPTION 'forum localized content identity is immutable';
        END IF;
        IF ROW(OLD.title, OLD.slug, OLD.body) IS NOT DISTINCT FROM
           ROW(NEW.title, NEW.slug, NEW.body) THEN
            RETURN NEW;
        END IF;
        content_changed := ROW(OLD.title, OLD.body) IS DISTINCT FROM ROW(NEW.title, NEW.body);
    ELSE
        content_changed := TRUE;
    END IF;

    -- Serialize capture against moderation, even for direct SQL body writers.
    SELECT status INTO STRICT topic_status FROM forum_topics
    WHERE tenant_id = NEW.tenant_id AND id = NEW.topic_id
    FOR NO KEY UPDATE;

    event_sequence_no := forum_append_domain_event(
        NEW.tenant_id, 'topic', NEW.topic_id, 'forum.topic.updated', NULL,
        jsonb_build_object(
            'topic_id', NEW.topic_id,
            'change_scope', 'translation',
            'locale', NEW.locale,
            'quote_content_snapshot', content_changed,
            'capture_status', topic_status
        )
    );

    IF content_changed THEN
        INSERT INTO forum_quote_content_snapshots
            (tenant_id, target_kind, target_id, locale, title, body, content_event_sequence_no)
        VALUES
            (NEW.tenant_id, 'topic', NEW.topic_id, NEW.locale, NEW.title, NEW.body, event_sequence_no);

        INSERT INTO forum_relation_revisions
            (tenant_id, target_kind, target_id, locale, projection_fingerprint)
        VALUES
            (NEW.tenant_id, 'topic', NEW.topic_id, NEW.locale, 'unmaterialized');

        IF topic_status = 'open' THEN
            INSERT INTO forum_quote_content_publications
                (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
            SELECT tenant_id, snapshot_id, 'content_capture', event_sequence_no, 'open'
            FROM forum_quote_content_snapshots
            WHERE tenant_id = NEW.tenant_id AND target_kind = 'topic'
              AND target_id = NEW.topic_id AND locale = NEW.locale
              AND content_event_sequence_no = event_sequence_no
            ON CONFLICT (tenant_id, snapshot_id) DO NOTHING;
        END IF;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION forum_capture_reply_quote_content()
RETURNS trigger AS $$
DECLARE
    event_sequence_no bigint;
    reply_status text;
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM 1 FROM forum_replies
        WHERE tenant_id = OLD.tenant_id AND id = OLD.reply_id
        FOR NO KEY UPDATE;
        RETURN OLD;
    END IF;
    IF TG_OP = 'UPDATE' THEN
        IF ROW(OLD.tenant_id, OLD.reply_id, OLD.locale) IS DISTINCT FROM
           ROW(NEW.tenant_id, NEW.reply_id, NEW.locale) THEN
            RAISE EXCEPTION 'forum localized content identity is immutable';
        END IF;
        IF OLD.body IS NOT DISTINCT FROM NEW.body THEN
            RETURN NEW;
        END IF;
    END IF;

    SELECT status INTO STRICT reply_status FROM forum_replies
    WHERE tenant_id = NEW.tenant_id AND id = NEW.reply_id
    FOR NO KEY UPDATE;

    event_sequence_no := forum_append_domain_event(
        NEW.tenant_id, 'reply', NEW.reply_id, 'forum.reply.updated', NULL,
        jsonb_build_object(
            'reply_id', NEW.reply_id,
            'change_scope', 'body',
            'locale', NEW.locale,
            'quote_content_snapshot', TRUE,
            'capture_status', reply_status
        )
    );

    INSERT INTO forum_quote_content_snapshots
        (tenant_id, target_kind, target_id, locale, title, body, content_event_sequence_no)
    VALUES
        (NEW.tenant_id, 'reply', NEW.reply_id, NEW.locale, NULL, NEW.body, event_sequence_no);

    INSERT INTO forum_relation_revisions
        (tenant_id, target_kind, target_id, locale, projection_fingerprint)
    VALUES
        (NEW.tenant_id, 'reply', NEW.reply_id, NEW.locale, 'unmaterialized');

    IF reply_status = 'approved' THEN
        INSERT INTO forum_quote_content_publications
            (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
        SELECT tenant_id, snapshot_id, 'content_capture', event_sequence_no, 'approved'
        FROM forum_quote_content_snapshots
        WHERE tenant_id = NEW.tenant_id AND target_kind = 'reply'
          AND target_id = NEW.reply_id AND locale = NEW.locale
          AND content_event_sequence_no = event_sequence_no
        ON CONFLICT (tenant_id, snapshot_id) DO NOTHING;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS forum_80_topic_translation_events ON forum_topic_translations;
CREATE TRIGGER forum_80_topic_translation_events
AFTER INSERT OR UPDATE OR DELETE ON forum_topic_translations
FOR EACH ROW EXECUTE FUNCTION forum_capture_topic_quote_content();

DROP TRIGGER IF EXISTS forum_80_reply_body_events ON forum_reply_bodies;
CREATE TRIGGER forum_80_reply_body_events
AFTER INSERT OR UPDATE OR DELETE ON forum_reply_bodies
FOR EACH ROW EXECUTE FUNCTION forum_capture_reply_quote_content();

CREATE OR REPLACE FUNCTION forum_admit_latest_topic_quote_content()
RETURNS trigger AS $$
DECLARE
    event_sequence_no bigint;
    event_old_status text;
    event_new_status text;
BEGIN
    SELECT sequence_no, payload->>'old_status', payload->>'new_status'
      INTO event_sequence_no, event_old_status, event_new_status
    FROM forum_domain_events
    WHERE tenant_id = NEW.tenant_id AND aggregate_type = 'topic'
      AND aggregate_id = NEW.id AND event_type = 'forum.topic.status_changed'
    ORDER BY sequence_no DESC LIMIT 1;

    IF event_sequence_no IS NULL
       OR event_old_status IS DISTINCT FROM OLD.status
       OR event_new_status IS DISTINCT FROM NEW.status
    THEN
        RAISE EXCEPTION 'forum topic publication status event is unavailable';
    END IF;

    INSERT INTO forum_quote_content_publications
        (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
    SELECT latest.tenant_id, latest.snapshot_id, 'status_transition', event_sequence_no, 'open'
    FROM (
        SELECT DISTINCT ON (snapshot.locale) snapshot.tenant_id, snapshot.snapshot_id
        FROM forum_quote_content_snapshots snapshot
        WHERE snapshot.tenant_id = NEW.tenant_id
          AND snapshot.target_kind = 'topic' AND snapshot.target_id = NEW.id
          AND EXISTS (
              SELECT 1 FROM forum_topic_translations live
              WHERE live.tenant_id = snapshot.tenant_id
                AND live.topic_id = snapshot.target_id AND live.locale = snapshot.locale
          )
        ORDER BY snapshot.locale, snapshot.snapshot_id DESC
    ) latest
    WHERE NOT EXISTS (
        SELECT 1 FROM forum_quote_content_publications admitted
        WHERE admitted.tenant_id = latest.tenant_id
          AND admitted.snapshot_id = latest.snapshot_id
    )
    ON CONFLICT (tenant_id, snapshot_id) DO NOTHING;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER forum_81_topic_quote_publication
AFTER UPDATE OF status ON forum_topics
FOR EACH ROW
WHEN (OLD.status IS DISTINCT FROM NEW.status AND NEW.status = 'open')
EXECUTE FUNCTION forum_admit_latest_topic_quote_content();

CREATE OR REPLACE FUNCTION forum_admit_latest_reply_quote_content()
RETURNS trigger AS $$
DECLARE
    event_sequence_no bigint;
    event_old_status text;
    event_new_status text;
BEGIN
    SELECT sequence_no, payload->>'old_status', payload->>'new_status'
      INTO event_sequence_no, event_old_status, event_new_status
    FROM forum_domain_events
    WHERE tenant_id = NEW.tenant_id AND aggregate_type = 'reply'
      AND aggregate_id = NEW.id AND event_type = 'forum.reply.status_changed'
    ORDER BY sequence_no DESC LIMIT 1;

    IF event_sequence_no IS NULL
       OR event_old_status IS DISTINCT FROM OLD.status
       OR event_new_status IS DISTINCT FROM NEW.status
    THEN
        RAISE EXCEPTION 'forum reply publication status event is unavailable';
    END IF;

    INSERT INTO forum_quote_content_publications
        (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
    SELECT latest.tenant_id, latest.snapshot_id, 'status_transition', event_sequence_no, 'approved'
    FROM (
        SELECT DISTINCT ON (snapshot.locale) snapshot.tenant_id, snapshot.snapshot_id
        FROM forum_quote_content_snapshots snapshot
        WHERE snapshot.tenant_id = NEW.tenant_id
          AND snapshot.target_kind = 'reply' AND snapshot.target_id = NEW.id
          AND EXISTS (
              SELECT 1 FROM forum_reply_bodies live
              WHERE live.tenant_id = snapshot.tenant_id
                AND live.reply_id = snapshot.target_id AND live.locale = snapshot.locale
          )
        ORDER BY snapshot.locale, snapshot.snapshot_id DESC
    ) latest
    WHERE NOT EXISTS (
        SELECT 1 FROM forum_quote_content_publications admitted
        WHERE admitted.tenant_id = latest.tenant_id
          AND admitted.snapshot_id = latest.snapshot_id
    )
    ON CONFLICT (tenant_id, snapshot_id) DO NOTHING;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER forum_81_reply_quote_publication
AFTER UPDATE OF status ON forum_replies
FOR EACH ROW
WHEN (OLD.status IS DISTINCT FROM NEW.status AND NEW.status = 'approved')
EXECUTE FUNCTION forum_admit_latest_reply_quote_content();
"#;

const POSTGRES_DOWN: &str = r#"
DROP TRIGGER IF EXISTS forum_81_reply_quote_publication ON forum_replies;
DROP TRIGGER IF EXISTS forum_81_topic_quote_publication ON forum_topics;
DROP TRIGGER IF EXISTS forum_80_reply_body_events ON forum_reply_bodies;
DROP TRIGGER IF EXISTS forum_80_topic_translation_events ON forum_topic_translations;
DROP TRIGGER IF EXISTS forum_relation_revision_quote_content_map ON forum_relation_revisions;
CREATE TRIGGER forum_80_topic_translation_events
AFTER INSERT OR UPDATE ON forum_topic_translations
FOR EACH ROW EXECUTE FUNCTION forum_emit_topic_translation_event();
CREATE TRIGGER forum_80_reply_body_events
AFTER INSERT OR UPDATE ON forum_reply_bodies
FOR EACH ROW EXECUTE FUNCTION forum_emit_reply_body_event();
DROP FUNCTION IF EXISTS forum_admit_latest_reply_quote_content();
DROP FUNCTION IF EXISTS forum_admit_latest_topic_quote_content();
DROP FUNCTION IF EXISTS forum_capture_reply_quote_content();
DROP FUNCTION IF EXISTS forum_capture_topic_quote_content();
DROP FUNCTION IF EXISTS forum_map_relation_revision_quote_content();
"#;

const SQLITE_UP: &[&str] = &[
    r#"CREATE TRIGGER forum_topic_translation_identity_guard
BEFORE UPDATE OF tenant_id, topic_id, locale ON forum_topic_translations
FOR EACH ROW
WHEN OLD.tenant_id IS NOT NEW.tenant_id OR OLD.topic_id IS NOT NEW.topic_id
    OR OLD.locale IS NOT NEW.locale
BEGIN
    SELECT RAISE(ABORT, 'forum localized content identity is immutable');
END"#,
    r#"CREATE TRIGGER forum_reply_body_identity_guard
BEFORE UPDATE OF tenant_id, reply_id, locale ON forum_reply_bodies
FOR EACH ROW
WHEN OLD.tenant_id IS NOT NEW.tenant_id OR OLD.reply_id IS NOT NEW.reply_id
    OR OLD.locale IS NOT NEW.locale
BEGIN
    SELECT RAISE(ABORT, 'forum localized content identity is immutable');
END"#,
    r#"CREATE TRIGGER forum_relation_revision_quote_content_map
AFTER INSERT ON forum_relation_revisions
FOR EACH ROW
BEGIN
    INSERT INTO forum_quote_revision_content
        (tenant_id, target_kind, target_id, locale, relation_revision_id, snapshot_id)
    SELECT NEW.tenant_id, NEW.target_kind, NEW.target_id, NEW.locale,
           NEW.revision_id, snapshot.snapshot_id
    FROM forum_quote_content_snapshots snapshot
    WHERE snapshot.tenant_id = NEW.tenant_id
      AND snapshot.target_kind = NEW.target_kind
      AND snapshot.target_id = NEW.target_id
      AND snapshot.locale = NEW.locale
    ORDER BY snapshot.snapshot_id DESC LIMIT 1;

    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM forum_quote_revision_content
        WHERE tenant_id = NEW.tenant_id AND relation_revision_id = NEW.revision_id
    ) THEN RAISE(ABORT, 'forum relation revision has no quote content snapshot') END;

    INSERT INTO forum_user_mentions
        (tenant_id, source_kind, source_id, source_locale, source_revision_id,
         mentioned_user_id, handle_snapshot, created_at)
    SELECT NEW.tenant_id, NEW.target_kind, NEW.target_id, NEW.locale, NEW.revision_id,
           old.mentioned_user_id, old.handle_snapshot, old.created_at
    FROM forum_user_mentions old
    WHERE NEW.projection_fingerprint = 'unmaterialized'
      AND old.tenant_id = NEW.tenant_id
      AND old.source_revision_id = (
          SELECT MAX(previous.revision_id) FROM forum_relation_revisions previous
          WHERE previous.tenant_id = NEW.tenant_id AND previous.target_kind = NEW.target_kind
            AND previous.target_id = NEW.target_id AND previous.locale = NEW.locale
            AND previous.revision_id < NEW.revision_id
      );

    INSERT INTO forum_audience_mentions
        (tenant_id, source_kind, source_id, source_locale, source_revision_id, audience, created_at)
    SELECT NEW.tenant_id, NEW.target_kind, NEW.target_id, NEW.locale, NEW.revision_id,
           old.audience, old.created_at
    FROM forum_audience_mentions old
    WHERE NEW.projection_fingerprint = 'unmaterialized'
      AND old.tenant_id = NEW.tenant_id
      AND old.source_revision_id = (
          SELECT MAX(previous.revision_id) FROM forum_relation_revisions previous
          WHERE previous.tenant_id = NEW.tenant_id AND previous.target_kind = NEW.target_kind
            AND previous.target_id = NEW.target_id AND previous.locale = NEW.locale
            AND previous.revision_id < NEW.revision_id
      );

    INSERT INTO forum_quotes
        (tenant_id, source_kind, source_id, source_locale, source_revision_id,
         quoted_kind, quoted_id, quoted_revision_id, created_at)
    SELECT NEW.tenant_id, NEW.target_kind, NEW.target_id, NEW.locale, NEW.revision_id,
           old.quoted_kind, old.quoted_id, old.quoted_revision_id, old.created_at
    FROM forum_quotes old
    WHERE NEW.projection_fingerprint = 'unmaterialized'
      AND old.tenant_id = NEW.tenant_id
      AND old.source_revision_id = (
          SELECT MAX(previous.revision_id) FROM forum_relation_revisions previous
          WHERE previous.tenant_id = NEW.tenant_id AND previous.target_kind = NEW.target_kind
            AND previous.target_id = NEW.target_id AND previous.locale = NEW.locale
            AND previous.revision_id < NEW.revision_id
      );
END"#,
    "DROP TRIGGER IF EXISTS forum_80_topic_translation_insert_event",
    r#"CREATE TRIGGER forum_80_topic_translation_insert_event
AFTER INSERT ON forum_topic_translations
FOR EACH ROW
BEGIN
    INSERT INTO forum_domain_events
        (event_id, tenant_id, aggregate_type, aggregate_id, event_type, schema_version, actor_id, payload)
    VALUES (
        randomblob(16), NEW.tenant_id, 'topic', NEW.topic_id, 'forum.topic.updated', 1, NULL,
        json_object('topic_id', lower(hex(NEW.topic_id)), 'change_scope', 'translation',
                    'locale', NEW.locale, 'quote_content_snapshot', 1,
                    'capture_status', (SELECT status FROM forum_topics
                        WHERE tenant_id = NEW.tenant_id AND id = NEW.topic_id))
    );
    INSERT INTO forum_quote_content_snapshots
        (tenant_id, target_kind, target_id, locale, title, body, content_event_sequence_no)
    VALUES (NEW.tenant_id, 'topic', NEW.topic_id, NEW.locale, NEW.title, NEW.body, last_insert_rowid());
    INSERT INTO forum_relation_revisions
        (tenant_id, target_kind, target_id, locale, projection_fingerprint)
    VALUES (NEW.tenant_id, 'topic', NEW.topic_id, NEW.locale, 'unmaterialized');
    INSERT INTO forum_quote_content_publications
        (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
    SELECT snapshot.tenant_id, snapshot.snapshot_id, 'content_capture',
           snapshot.content_event_sequence_no, 'open'
    FROM forum_quote_content_snapshots snapshot
    JOIN forum_topics topic ON topic.tenant_id = snapshot.tenant_id AND topic.id = snapshot.target_id
    WHERE snapshot.tenant_id = NEW.tenant_id AND snapshot.target_kind = 'topic'
      AND snapshot.target_id = NEW.topic_id AND snapshot.locale = NEW.locale
      AND snapshot.snapshot_id = (
          SELECT MAX(latest.snapshot_id) FROM forum_quote_content_snapshots latest
          WHERE latest.tenant_id = NEW.tenant_id AND latest.target_kind = 'topic'
            AND latest.target_id = NEW.topic_id AND latest.locale = NEW.locale
      )
      AND topic.status = 'open'
    ON CONFLICT (tenant_id, snapshot_id) DO NOTHING;
END"#,
    "DROP TRIGGER IF EXISTS forum_80_topic_translation_update_event",
    r#"CREATE TRIGGER forum_80_topic_translation_update_event
AFTER UPDATE ON forum_topic_translations
FOR EACH ROW
WHEN OLD.title IS NOT NEW.title OR OLD.slug IS NOT NEW.slug OR OLD.body IS NOT NEW.body
BEGIN
    INSERT INTO forum_domain_events
        (event_id, tenant_id, aggregate_type, aggregate_id, event_type, schema_version, actor_id, payload)
    VALUES (
        randomblob(16), NEW.tenant_id, 'topic', NEW.topic_id, 'forum.topic.updated', 1, NULL,
        json_object('topic_id', lower(hex(NEW.topic_id)), 'change_scope', 'translation',
                    'locale', NEW.locale,
                    'quote_content_snapshot',
                    CASE WHEN OLD.title IS NOT NEW.title OR OLD.body IS NOT NEW.body THEN 1 ELSE 0 END,
                    'capture_status', (SELECT status FROM forum_topics
                        WHERE tenant_id = NEW.tenant_id AND id = NEW.topic_id))
    );
    INSERT INTO forum_quote_content_snapshots
        (tenant_id, target_kind, target_id, locale, title, body, content_event_sequence_no)
    SELECT NEW.tenant_id, 'topic', NEW.topic_id, NEW.locale, NEW.title, NEW.body, last_insert_rowid()
    WHERE OLD.title IS NOT NEW.title OR OLD.body IS NOT NEW.body;
    INSERT INTO forum_relation_revisions
        (tenant_id, target_kind, target_id, locale, projection_fingerprint)
    SELECT NEW.tenant_id, 'topic', NEW.topic_id, NEW.locale, 'unmaterialized'
    WHERE OLD.title IS NOT NEW.title OR OLD.body IS NOT NEW.body;
    INSERT INTO forum_quote_content_publications
        (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
    SELECT snapshot.tenant_id, snapshot.snapshot_id, 'content_capture',
           snapshot.content_event_sequence_no, 'open'
    FROM forum_quote_content_snapshots snapshot
    JOIN forum_topics topic ON topic.tenant_id = snapshot.tenant_id AND topic.id = snapshot.target_id
    WHERE (OLD.title IS NOT NEW.title OR OLD.body IS NOT NEW.body)
      AND snapshot.tenant_id = NEW.tenant_id AND snapshot.target_kind = 'topic'
      AND snapshot.target_id = NEW.topic_id AND snapshot.locale = NEW.locale
      AND snapshot.snapshot_id = (
          SELECT MAX(latest.snapshot_id) FROM forum_quote_content_snapshots latest
          WHERE latest.tenant_id = NEW.tenant_id AND latest.target_kind = 'topic'
            AND latest.target_id = NEW.topic_id AND latest.locale = NEW.locale
      )
      AND topic.status = 'open'
    ON CONFLICT (tenant_id, snapshot_id) DO NOTHING;
END"#,
    "DROP TRIGGER IF EXISTS forum_80_reply_body_insert_event",
    r#"CREATE TRIGGER forum_80_reply_body_insert_event
AFTER INSERT ON forum_reply_bodies
FOR EACH ROW
BEGIN
    INSERT INTO forum_domain_events
        (event_id, tenant_id, aggregate_type, aggregate_id, event_type, schema_version, actor_id, payload)
    VALUES (
        randomblob(16), NEW.tenant_id, 'reply', NEW.reply_id, 'forum.reply.updated', 1, NULL,
        json_object('reply_id', lower(hex(NEW.reply_id)), 'change_scope', 'body',
                    'locale', NEW.locale, 'quote_content_snapshot', 1,
                    'capture_status', (SELECT status FROM forum_replies
                        WHERE tenant_id = NEW.tenant_id AND id = NEW.reply_id))
    );
    INSERT INTO forum_quote_content_snapshots
        (tenant_id, target_kind, target_id, locale, title, body, content_event_sequence_no)
    VALUES (NEW.tenant_id, 'reply', NEW.reply_id, NEW.locale, NULL, NEW.body, last_insert_rowid());
    INSERT INTO forum_relation_revisions
        (tenant_id, target_kind, target_id, locale, projection_fingerprint)
    VALUES (NEW.tenant_id, 'reply', NEW.reply_id, NEW.locale, 'unmaterialized');
    INSERT INTO forum_quote_content_publications
        (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
    SELECT snapshot.tenant_id, snapshot.snapshot_id, 'content_capture',
           snapshot.content_event_sequence_no, 'approved'
    FROM forum_quote_content_snapshots snapshot
    JOIN forum_replies reply ON reply.tenant_id = snapshot.tenant_id AND reply.id = snapshot.target_id
    WHERE snapshot.tenant_id = NEW.tenant_id AND snapshot.target_kind = 'reply'
      AND snapshot.target_id = NEW.reply_id AND snapshot.locale = NEW.locale
      AND snapshot.snapshot_id = (
          SELECT MAX(latest.snapshot_id) FROM forum_quote_content_snapshots latest
          WHERE latest.tenant_id = NEW.tenant_id AND latest.target_kind = 'reply'
            AND latest.target_id = NEW.reply_id AND latest.locale = NEW.locale
      )
      AND reply.status = 'approved'
    ON CONFLICT (tenant_id, snapshot_id) DO NOTHING;
END"#,
    "DROP TRIGGER IF EXISTS forum_80_reply_body_update_event",
    r#"CREATE TRIGGER forum_80_reply_body_update_event
AFTER UPDATE ON forum_reply_bodies
FOR EACH ROW
WHEN OLD.body IS NOT NEW.body
BEGIN
    INSERT INTO forum_domain_events
        (event_id, tenant_id, aggregate_type, aggregate_id, event_type, schema_version, actor_id, payload)
    VALUES (
        randomblob(16), NEW.tenant_id, 'reply', NEW.reply_id, 'forum.reply.updated', 1, NULL,
        json_object('reply_id', lower(hex(NEW.reply_id)), 'change_scope', 'body',
                    'locale', NEW.locale, 'quote_content_snapshot', 1,
                    'capture_status', (SELECT status FROM forum_replies
                        WHERE tenant_id = NEW.tenant_id AND id = NEW.reply_id))
    );
    INSERT INTO forum_quote_content_snapshots
        (tenant_id, target_kind, target_id, locale, title, body, content_event_sequence_no)
    VALUES (NEW.tenant_id, 'reply', NEW.reply_id, NEW.locale, NULL, NEW.body, last_insert_rowid());
    INSERT INTO forum_relation_revisions
        (tenant_id, target_kind, target_id, locale, projection_fingerprint)
    VALUES (NEW.tenant_id, 'reply', NEW.reply_id, NEW.locale, 'unmaterialized');
    INSERT INTO forum_quote_content_publications
        (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
    SELECT snapshot.tenant_id, snapshot.snapshot_id, 'content_capture',
           snapshot.content_event_sequence_no, 'approved'
    FROM forum_quote_content_snapshots snapshot
    JOIN forum_replies reply ON reply.tenant_id = snapshot.tenant_id AND reply.id = snapshot.target_id
    WHERE snapshot.tenant_id = NEW.tenant_id AND snapshot.target_kind = 'reply'
      AND snapshot.target_id = NEW.reply_id AND snapshot.locale = NEW.locale
      AND snapshot.snapshot_id = (
          SELECT MAX(latest.snapshot_id) FROM forum_quote_content_snapshots latest
          WHERE latest.tenant_id = NEW.tenant_id AND latest.target_kind = 'reply'
            AND latest.target_id = NEW.reply_id AND latest.locale = NEW.locale
      )
      AND reply.status = 'approved'
    ON CONFLICT (tenant_id, snapshot_id) DO NOTHING;
END"#,
    "DROP TRIGGER IF EXISTS forum_80_topic_status_event",
    r#"CREATE TRIGGER forum_80_topic_status_event
AFTER UPDATE OF status ON forum_topics
FOR EACH ROW
WHEN OLD.status IS NOT NEW.status
BEGIN
    INSERT INTO forum_domain_events
        (event_id, tenant_id, aggregate_type, aggregate_id, event_type, schema_version, actor_id, payload)
    VALUES (
        randomblob(16), NEW.tenant_id, 'topic', NEW.id, 'forum.topic.status_changed', 1, NULL,
        json_object('topic_id', lower(hex(NEW.id)), 'old_status', OLD.status, 'new_status', NEW.status)
    );
    INSERT INTO forum_quote_content_publications
        (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
    SELECT snapshot.tenant_id, snapshot.snapshot_id, 'status_transition',
           (SELECT MAX(event.sequence_no) FROM forum_domain_events event
            WHERE event.tenant_id = NEW.tenant_id AND event.aggregate_type = 'topic'
              AND event.aggregate_id = NEW.id AND event.event_type = 'forum.topic.status_changed'
              AND json_extract(event.payload, '$.new_status') = NEW.status),
           'open'
    FROM forum_quote_content_snapshots snapshot
    WHERE NEW.status = 'open' AND snapshot.tenant_id = NEW.tenant_id
      AND snapshot.target_kind = 'topic' AND snapshot.target_id = NEW.id
      AND EXISTS (
          SELECT 1 FROM forum_topic_translations live
          WHERE live.tenant_id = snapshot.tenant_id
            AND live.topic_id = snapshot.target_id AND live.locale = snapshot.locale
      )
      AND snapshot.snapshot_id = (
          SELECT MAX(latest.snapshot_id) FROM forum_quote_content_snapshots latest
          WHERE latest.tenant_id = NEW.tenant_id AND latest.target_kind = 'topic'
            AND latest.target_id = NEW.id AND latest.locale = snapshot.locale
      )
      AND NOT EXISTS (
          SELECT 1 FROM forum_quote_content_publications admitted
          WHERE admitted.tenant_id = snapshot.tenant_id
            AND admitted.snapshot_id = snapshot.snapshot_id
      )
    ON CONFLICT (tenant_id, snapshot_id) DO NOTHING;
END"#,
    "DROP TRIGGER IF EXISTS forum_80_reply_status_event",
    r#"CREATE TRIGGER forum_80_reply_status_event
AFTER UPDATE OF status ON forum_replies
FOR EACH ROW
WHEN OLD.status IS NOT NEW.status
BEGIN
    INSERT INTO forum_domain_events
        (event_id, tenant_id, aggregate_type, aggregate_id, event_type, schema_version, actor_id, payload)
    VALUES (
        randomblob(16), NEW.tenant_id, 'reply', NEW.id, 'forum.reply.status_changed', 1, NULL,
        json_object('reply_id', lower(hex(NEW.id)), 'topic_id', lower(hex(NEW.topic_id)),
                    'old_status', OLD.status, 'new_status', NEW.status)
    );
    INSERT INTO forum_quote_content_publications
        (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
    SELECT snapshot.tenant_id, snapshot.snapshot_id, 'status_transition',
           (SELECT MAX(event.sequence_no) FROM forum_domain_events event
            WHERE event.tenant_id = NEW.tenant_id AND event.aggregate_type = 'reply'
              AND event.aggregate_id = NEW.id AND event.event_type = 'forum.reply.status_changed'
              AND json_extract(event.payload, '$.new_status') = NEW.status),
           'approved'
    FROM forum_quote_content_snapshots snapshot
    WHERE NEW.status = 'approved' AND snapshot.tenant_id = NEW.tenant_id
      AND snapshot.target_kind = 'reply' AND snapshot.target_id = NEW.id
      AND EXISTS (
          SELECT 1 FROM forum_reply_bodies live
          WHERE live.tenant_id = snapshot.tenant_id
            AND live.reply_id = snapshot.target_id AND live.locale = snapshot.locale
      )
      AND snapshot.snapshot_id = (
          SELECT MAX(latest.snapshot_id) FROM forum_quote_content_snapshots latest
          WHERE latest.tenant_id = NEW.tenant_id AND latest.target_kind = 'reply'
            AND latest.target_id = NEW.id AND latest.locale = snapshot.locale
      )
      AND NOT EXISTS (
          SELECT 1 FROM forum_quote_content_publications admitted
          WHERE admitted.tenant_id = snapshot.tenant_id
            AND admitted.snapshot_id = snapshot.snapshot_id
      )
    ON CONFLICT (tenant_id, snapshot_id) DO NOTHING;
END"#,
];

const SQLITE_DOWN: &[&str] = &[
    "DROP TRIGGER IF EXISTS forum_reply_body_identity_guard",
    "DROP TRIGGER IF EXISTS forum_topic_translation_identity_guard",
    "DROP TRIGGER IF EXISTS forum_80_reply_status_event",
    "DROP TRIGGER IF EXISTS forum_80_topic_status_event",
    "DROP TRIGGER IF EXISTS forum_80_reply_body_update_event",
    "DROP TRIGGER IF EXISTS forum_80_reply_body_insert_event",
    "DROP TRIGGER IF EXISTS forum_80_topic_translation_update_event",
    "DROP TRIGGER IF EXISTS forum_80_topic_translation_insert_event",
    "DROP TRIGGER IF EXISTS forum_relation_revision_quote_content_map",
    r#"CREATE TRIGGER forum_80_topic_translation_insert_event
AFTER INSERT ON forum_topic_translations
FOR EACH ROW
WHEN (SELECT COUNT(*) FROM forum_topic_translations
      WHERE tenant_id = NEW.tenant_id AND topic_id = NEW.topic_id) > 1
BEGIN
    INSERT INTO forum_domain_events
        (event_id, tenant_id, aggregate_type, aggregate_id, event_type, schema_version, actor_id, payload)
    VALUES (randomblob(16), NEW.tenant_id, 'topic', NEW.topic_id, 'forum.topic.updated', 1, NULL,
            json_object('topic_id', lower(hex(NEW.topic_id)), 'change_scope', 'translation', 'locale', NEW.locale));
END"#,
    r#"CREATE TRIGGER forum_80_topic_translation_update_event
AFTER UPDATE ON forum_topic_translations
FOR EACH ROW
WHEN OLD.title IS NOT NEW.title OR OLD.slug IS NOT NEW.slug OR OLD.body IS NOT NEW.body
BEGIN
    INSERT INTO forum_domain_events
        (event_id, tenant_id, aggregate_type, aggregate_id, event_type, schema_version, actor_id, payload)
    VALUES (randomblob(16), NEW.tenant_id, 'topic', NEW.topic_id, 'forum.topic.updated', 1, NULL,
            json_object('topic_id', lower(hex(NEW.topic_id)), 'change_scope', 'translation', 'locale', NEW.locale));
END"#,
    r#"CREATE TRIGGER forum_80_reply_body_insert_event
AFTER INSERT ON forum_reply_bodies
FOR EACH ROW
WHEN (SELECT COUNT(*) FROM forum_reply_bodies
      WHERE tenant_id = NEW.tenant_id AND reply_id = NEW.reply_id) > 1
BEGIN
    INSERT INTO forum_domain_events
        (event_id, tenant_id, aggregate_type, aggregate_id, event_type, schema_version, actor_id, payload)
    VALUES (randomblob(16), NEW.tenant_id, 'reply', NEW.reply_id, 'forum.reply.updated', 1, NULL,
            json_object('reply_id', lower(hex(NEW.reply_id)), 'change_scope', 'body', 'locale', NEW.locale));
END"#,
    r#"CREATE TRIGGER forum_80_reply_body_update_event
AFTER UPDATE ON forum_reply_bodies
FOR EACH ROW WHEN OLD.body IS NOT NEW.body
BEGIN
    INSERT INTO forum_domain_events
        (event_id, tenant_id, aggregate_type, aggregate_id, event_type, schema_version, actor_id, payload)
    VALUES (randomblob(16), NEW.tenant_id, 'reply', NEW.reply_id, 'forum.reply.updated', 1, NULL,
            json_object('reply_id', lower(hex(NEW.reply_id)), 'change_scope', 'body', 'locale', NEW.locale));
END"#,
    r#"CREATE TRIGGER forum_80_topic_status_event
AFTER UPDATE OF status ON forum_topics
FOR EACH ROW WHEN OLD.status IS NOT NEW.status
BEGIN
    INSERT INTO forum_domain_events
        (event_id, tenant_id, aggregate_type, aggregate_id, event_type, schema_version, actor_id, payload)
    VALUES (randomblob(16), NEW.tenant_id, 'topic', NEW.id, 'forum.topic.status_changed', 1, NULL,
            json_object('topic_id', lower(hex(NEW.id)), 'old_status', OLD.status, 'new_status', NEW.status));
END"#,
    r#"CREATE TRIGGER forum_80_reply_status_event
AFTER UPDATE OF status ON forum_replies
FOR EACH ROW WHEN OLD.status IS NOT NEW.status
BEGIN
    INSERT INTO forum_domain_events
        (event_id, tenant_id, aggregate_type, aggregate_id, event_type, schema_version, actor_id, payload)
    VALUES (randomblob(16), NEW.tenant_id, 'reply', NEW.id, 'forum.reply.status_changed', 1, NULL,
            json_object('reply_id', lower(hex(NEW.id)), 'topic_id', lower(hex(NEW.topic_id)),
                        'old_status', OLD.status, 'new_status', NEW.status));
END"#,
];

async fn up_postgres(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .get_connection()
        .execute_unprepared(POSTGRES_UP)
        .await?;
    Ok(())
}

async fn down_postgres(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    ensure_no_quote_content_snapshots(manager).await?;
    manager
        .get_connection()
        .execute_unprepared(POSTGRES_DOWN)
        .await?;
    Ok(())
}

async fn up_sqlite(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let connection = manager.get_connection();
    for statement in SQLITE_UP {
        connection.execute_unprepared(statement).await?;
    }
    Ok(())
}

async fn down_sqlite(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    ensure_no_quote_content_snapshots(manager).await?;
    let connection = manager.get_connection();
    for statement in SQLITE_DOWN {
        connection.execute_unprepared(statement).await?;
    }
    Ok(())
}
