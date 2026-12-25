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
        install(manager, POSTGRES_REPAIR).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Restore the exact historical function definition on a schema
        // downgrade. Neither direction rewrites retained relation evidence.
        let historical = POSTGRES_REPAIR.replace("prior_edge", "old");
        install(manager, &historical).await
    }
}

async fn install(manager: &SchemaManager<'_>, postgres_sql: &str) -> Result<(), DbErr> {
    match manager.get_database_backend() {
        DatabaseBackend::Postgres => {
            manager
                .get_connection()
                .execute_unprepared(postgres_sql)
                .await?;
        }
        // SQLite does not bind OLD/NEW as PL/pgSQL record variables.
        DatabaseBackend::Sqlite => {}
        backend => {
            return Err(DbErr::Custom(format!(
                "Forum relation revision alias repair does not support {backend:?}"
            )));
        }
    }
    Ok(())
}

// PostgreSQL trigger functions have an implicit OLD record even on INSERT.
// Using old as an SQL relation alias makes old.mentioned_user_id resolve to
// that record instead of the prior-revision relation. Keep the historical
// copy predicates and append-only evidence identical; only rename the three
// conflicting aliases. SQLite's historical SQL has no such ambiguity.
const POSTGRES_REPAIR: &str = r#"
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
                   NEW.revision_id, prior_edge.mentioned_user_id, prior_edge.handle_snapshot, prior_edge.created_at
            FROM forum_user_mentions prior_edge
            WHERE prior_edge.tenant_id = NEW.tenant_id
              AND prior_edge.source_revision_id = previous_revision_id;

            INSERT INTO forum_audience_mentions
                (tenant_id, source_kind, source_id, source_locale, source_revision_id,
                 audience, created_at)
            SELECT NEW.tenant_id, NEW.target_kind, NEW.target_id, NEW.locale,
                   NEW.revision_id, prior_edge.audience, prior_edge.created_at
            FROM forum_audience_mentions prior_edge
            WHERE prior_edge.tenant_id = NEW.tenant_id
              AND prior_edge.source_revision_id = previous_revision_id;

            INSERT INTO forum_quotes
                (tenant_id, source_kind, source_id, source_locale, source_revision_id,
                 quoted_kind, quoted_id, quoted_revision_id, created_at)
            SELECT NEW.tenant_id, NEW.target_kind, NEW.target_id, NEW.locale,
                   NEW.revision_id, prior_edge.quoted_kind, prior_edge.quoted_id,
                   prior_edge.quoted_revision_id, prior_edge.created_at
            FROM forum_quotes prior_edge
            WHERE prior_edge.tenant_id = NEW.tenant_id
              AND prior_edge.source_revision_id = previous_revision_id;
        END IF;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;
"#;
