use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = manager.get_database_backend();
        let txn = manager.get_connection().begin().await?;
        match backend {
            DbBackend::Postgres => {
                txn.execute_unprepared("LOCK TABLE taxonomy_terms, taxonomy_term_translations, taxonomy_term_aliases IN SHARE ROW EXCLUSIVE MODE").await?;
            }
            DbBackend::Sqlite => {
                // Reserve SQLite's writer before inspecting retained rows.
                txn.execute_unprepared(
                    "UPDATE taxonomy_terms SET tenant_id = tenant_id WHERE 1 = 0",
                )
                .await?;
            }
            _ => {
                return Err(DbErr::Migration(
                    "Unsupported Taxonomy localized identity backend".into(),
                ));
            }
        }
        for (table, source) in [
            ("taxonomy_term_translations", "translation"),
            ("taxonomy_term_aliases", "alias"),
        ] {
            let sql = format!(
                "SELECT 1 FROM {table} child WHERE NOT EXISTS (SELECT 1 FROM taxonomy_terms term WHERE term.id = child.term_id AND term.tenant_id = child.tenant_id) LIMIT 1"
            );
            if txn
                .query_one_raw(Statement::from_string(backend, sql))
                .await?
                .is_some()
            {
                txn.rollback().await?;
                return Err(DbErr::Migration(format!(
                    "Taxonomy localized {source} tenant identity mismatch; reconcile before migration"
                )));
            }
        }
        match backend {
            DbBackend::Postgres => {
                txn.execute_unprepared(POSTGRES_UP).await?;
            }
            DbBackend::Sqlite => {
                for sql in SQLITE_UP {
                    txn.execute_unprepared(sql).await?;
                }
            }
            _ => {
                return Err(DbErr::Migration(
                    "Unsupported Taxonomy localized identity backend".into(),
                ));
            }
        }
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        match manager.get_database_backend() {
            DbBackend::Postgres => {
                txn.execute_unprepared(POSTGRES_DOWN).await?;
            }
            DbBackend::Sqlite => {
                for sql in SQLITE_DOWN {
                    txn.execute_unprepared(sql).await?;
                }
            }
            _ => {
                return Err(DbErr::Migration(
                    "Unsupported Taxonomy localized identity backend".into(),
                ));
            }
        }
        txn.commit().await
    }
}

// Keep the historical deletion cascade. A referenced term identity cannot
// be reassigned; the owner treats its tenant and UUID as immutable.
const POSTGRES_UP: &str = r#"
ALTER TABLE taxonomy_term_translations
    ADD CONSTRAINT fk_taxonomy_term_translations_tenant_term
    FOREIGN KEY (tenant_id, term_id) REFERENCES taxonomy_terms (tenant_id, id)
    ON UPDATE RESTRICT ON DELETE CASCADE;
ALTER TABLE taxonomy_term_aliases
    ADD CONSTRAINT fk_taxonomy_term_aliases_tenant_term
    FOREIGN KEY (tenant_id, term_id) REFERENCES taxonomy_terms (tenant_id, id)
    ON UPDATE RESTRICT ON DELETE CASCADE;
ALTER TABLE taxonomy_term_translations DROP CONSTRAINT fk_taxonomy_term_translations_term;
ALTER TABLE taxonomy_term_aliases DROP CONSTRAINT fk_taxonomy_term_aliases_term;
"#;

const POSTGRES_DOWN: &str = r#"
ALTER TABLE taxonomy_term_translations ADD CONSTRAINT fk_taxonomy_term_translations_term
    FOREIGN KEY (term_id) REFERENCES taxonomy_terms (id) ON UPDATE CASCADE ON DELETE CASCADE;
ALTER TABLE taxonomy_term_aliases ADD CONSTRAINT fk_taxonomy_term_aliases_term
    FOREIGN KEY (term_id) REFERENCES taxonomy_terms (id) ON UPDATE CASCADE ON DELETE CASCADE;
ALTER TABLE taxonomy_term_translations DROP CONSTRAINT fk_taxonomy_term_translations_tenant_term;
ALTER TABLE taxonomy_term_aliases DROP CONSTRAINT fk_taxonomy_term_aliases_tenant_term;
"#;

// SQLite cannot add a foreign key without rebuilding the owning table. Retain
// the existing cascading deletion FK and enforce its tenant component and
// referenced-term identity restriction with local guards.
const SQLITE_UP: &[&str] = &[
    r#"CREATE TRIGGER taxonomy_translation_tenant_insert BEFORE INSERT ON taxonomy_term_translations
       FOR EACH ROW WHEN NOT EXISTS (SELECT 1 FROM taxonomy_terms WHERE id = NEW.term_id AND tenant_id = NEW.tenant_id)
       BEGIN SELECT RAISE(ABORT, 'taxonomy translation tenant identity mismatch'); END"#,
    r#"CREATE TRIGGER taxonomy_translation_tenant_update BEFORE UPDATE OF tenant_id, term_id ON taxonomy_term_translations
       FOR EACH ROW WHEN NOT EXISTS (SELECT 1 FROM taxonomy_terms WHERE id = NEW.term_id AND tenant_id = NEW.tenant_id)
       BEGIN SELECT RAISE(ABORT, 'taxonomy translation tenant identity mismatch'); END"#,
    r#"CREATE TRIGGER taxonomy_alias_tenant_insert BEFORE INSERT ON taxonomy_term_aliases
       FOR EACH ROW WHEN NOT EXISTS (SELECT 1 FROM taxonomy_terms WHERE id = NEW.term_id AND tenant_id = NEW.tenant_id)
       BEGIN SELECT RAISE(ABORT, 'taxonomy alias tenant identity mismatch'); END"#,
    r#"CREATE TRIGGER taxonomy_alias_tenant_update BEFORE UPDATE OF tenant_id, term_id ON taxonomy_term_aliases
       FOR EACH ROW WHEN NOT EXISTS (SELECT 1 FROM taxonomy_terms WHERE id = NEW.term_id AND tenant_id = NEW.tenant_id)
       BEGIN SELECT RAISE(ABORT, 'taxonomy alias tenant identity mismatch'); END"#,
    r#"CREATE TRIGGER taxonomy_localized_term_identity_update BEFORE UPDATE OF id, tenant_id ON taxonomy_terms
       FOR EACH ROW WHEN (NEW.id <> OLD.id OR NEW.tenant_id <> OLD.tenant_id) AND (
           EXISTS (SELECT 1 FROM taxonomy_term_translations WHERE term_id = OLD.id AND tenant_id = OLD.tenant_id)
           OR EXISTS (SELECT 1 FROM taxonomy_term_aliases WHERE term_id = OLD.id AND tenant_id = OLD.tenant_id))
       BEGIN SELECT RAISE(ABORT, 'taxonomy localized term identity is referenced'); END"#,
];

const SQLITE_DOWN: &[&str] = &[
    "DROP TRIGGER taxonomy_localized_term_identity_update",
    "DROP TRIGGER taxonomy_alias_tenant_update",
    "DROP TRIGGER taxonomy_alias_tenant_insert",
    "DROP TRIGGER taxonomy_translation_tenant_update",
    "DROP TRIGGER taxonomy_translation_tenant_insert",
];
