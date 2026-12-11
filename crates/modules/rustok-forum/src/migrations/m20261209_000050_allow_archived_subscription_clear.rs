use sea_orm::{ConnectionTrait, DatabaseBackend};
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        install(manager, true).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        install(manager, false).await
    }
}

async fn install(manager: &SchemaManager<'_>, allow_clear: bool) -> Result<(), DbErr> {
    let sql = match manager.get_database_backend() {
        DatabaseBackend::Postgres => {
            POSTGRES_GUARD.replace("{clear}", if allow_clear { POSTGRES_CLEAR } else { "" })
        }
        DatabaseBackend::Sqlite => {
            SQLITE_GUARD.replace("{clear}", if allow_clear { SQLITE_CLEAR } else { "" })
        }
        backend => {
            return Err(DbErr::Custom(format!(
                "Forum archived subscription clear does not support {backend:?}"
            )));
        }
    };
    manager.get_connection().execute_unprepared(&sql).await?;
    Ok(())
}

// The ordinary active-target guard and shared subscription-scope trigger
// remain in place. Only an existing row's exact Normal reset is admitted on
// an archived destination. A source-only merge row can still move to a live
// destination. No archived insert or identity replacement is authorized.
const POSTGRES_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION forum_reject_archived_topic_subscription_write()
RETURNS trigger AS $$
DECLARE
    topic_status text;
BEGIN
    SELECT status::text
      INTO topic_status
      FROM forum_topics
     WHERE tenant_id = NEW.tenant_id
       AND id = NEW.topic_id;

    IF topic_status = 'archived' THEN
        {clear}
        RAISE EXCEPTION 'forum topic subscriptions cannot target archived topics';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;
"#;

const POSTGRES_CLEAR: &str = r#"
        IF TG_OP = 'UPDATE' THEN
            IF NEW.tenant_id = OLD.tenant_id
               AND NEW.topic_id = OLD.topic_id
               AND NEW.user_id = OLD.user_id
               AND NEW.created_at = OLD.created_at
               AND NEW.last_notified_at IS NOT DISTINCT FROM OLD.last_notified_at
               AND NEW.level = 'normal'
               AND NEW.notify_mentions
               AND NOT NEW.notify_replies
               AND NOT NEW.notify_new_topics
               AND NEW.digest_mode = 'disabled'
               AND NEW.revision = OLD.revision + 1
            THEN
                RETURN NEW;
            END IF;
        END IF;
"#;

const SQLITE_GUARD: &str = r#"
DROP TRIGGER IF EXISTS forum_topic_subscriptions_active_update;
CREATE TRIGGER forum_topic_subscriptions_active_update
BEFORE UPDATE ON forum_topic_subscriptions
FOR EACH ROW
WHEN EXISTS (
    SELECT 1
    FROM forum_topics topic
    WHERE topic.tenant_id = NEW.tenant_id
      AND topic.id = NEW.topic_id
      AND topic.status = 'archived'
)
{clear}
BEGIN
    SELECT RAISE(ABORT, 'forum topic subscriptions cannot target archived topics');
END;
"#;

const SQLITE_CLEAR: &str = r#"
AND NOT (
    NEW.tenant_id = OLD.tenant_id
    AND NEW.topic_id = OLD.topic_id
    AND NEW.user_id = OLD.user_id
    AND NEW.created_at = OLD.created_at
    AND NEW.last_notified_at IS OLD.last_notified_at
    AND NEW.level = 'normal'
    AND NEW.notify_mentions = 1
    AND NEW.notify_replies = 0
    AND NEW.notify_new_topics = 0
    AND NEW.digest_mode = 'disabled'
    AND NEW.revision = OLD.revision + 1
)
"#;
