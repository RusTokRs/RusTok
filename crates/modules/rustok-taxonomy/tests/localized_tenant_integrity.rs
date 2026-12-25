//! Test the existing-data upgrade and both storage backends, without a host.
use rustok_taxonomy::migrations::migrations;
use rustok_test_utils::{
    db::setup_test_db, postgres_fixture::with_postgres_databases_from_template0,
    unique_postgres_database_name,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, DbErr, RuntimeErr, Statement};
use sea_orm_migration::prelude::SchemaManager;
use uuid::Uuid;

const GUARD: &str = "m20261225_000020_enforce_taxonomy_localized_tenant_identity";

#[tokio::test]
async fn localized_tenant_upgrade_on_sqlite() {
    let db = setup_test_db().await;
    exercise(&db).await.unwrap();
    db.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn localized_tenant_upgrade_on_postgres() {
    let url = std::env::var("RUSTOK_TAXONOMY_TEST_DATABASE_URL")
        .expect("set an explicitly disposable PostgreSQL admin URL");
    let name = unique_postgres_database_name("taxonomy_localized_tenant");
    with_postgres_databases_from_template0(&url, [&name], |[fixture]| async move {
        exercise(&fixture.connection()).await
    })
    .await
    .unwrap();
}

async fn exercise(db: &DatabaseConnection) -> Result<(), DbErr> {
    let manager = SchemaManager::new(db);
    let migrations = migrations();
    // The guard needs only the original localized schema and composite owner key.
    // The Forum owner test independently executes the complete migration chain.
    for name in [
        "m20260329_000001_create_taxonomy_tables",
        "m20260711_000001_add_tenant_identity_key",
    ] {
        migrations
            .iter()
            .find(|m| m.name() == name)
            .expect("predecessor migration")
            .up(&manager)
            .await?;
    }
    let guard = migrations
        .iter()
        .find(|m| m.name() == GUARD)
        .expect("localized tenant guard migration");
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let term = Uuid::new_v4();
    let translation = Uuid::new_v4();
    let alias = Uuid::new_v4();
    db.execute_unprepared(&format!("INSERT INTO taxonomy_terms (id, tenant_id, kind, scope_type, scope_value, canonical_key) VALUES ('{term}', '{tenant_a}', 'category', 'module', 'forum', 'fixture')")).await?;
    for (table, id, slug) in [
        ("taxonomy_term_translations", translation, "copy"),
        ("taxonomy_term_aliases", alias, "alias"),
    ] {
        db.execute_unprepared(&format!("INSERT INTO {table} (id, term_id, tenant_id, locale, name, slug) VALUES ('{id}', '{term}', '{tenant_b}', 'en', 'Fixture', '{slug}')")).await?;
    }
    // Dirty predecessor must be refused without changing either row or installing partial guards.
    let error = guard
        .up(&manager)
        .await
        .expect_err("dirty upgrade must fail closed");
    assert!(
        matches!(error, DbErr::Migration(ref message) if message.contains("translation tenant identity mismatch"))
    );
    assert_eq!(
        tenant(db, "taxonomy_term_translations", translation).await?,
        tenant_b
    );
    assert_eq!(tenant(db, "taxonomy_term_aliases", alias).await?, tenant_b);
    db.execute_unprepared(&format!(
        "UPDATE taxonomy_term_translations SET tenant_id = '{tenant_a}' WHERE id='{translation}'"
    ))
    .await?;
    let error = guard
        .up(&manager)
        .await
        .expect_err("dirty alias upgrade must fail closed");
    assert!(
        matches!(error, DbErr::Migration(ref message) if message.contains("alias tenant identity mismatch"))
    );
    assert_eq!(tenant(db, "taxonomy_term_aliases", alias).await?, tenant_b);
    db.execute_unprepared(&format!(
        "UPDATE taxonomy_term_aliases SET tenant_id = '{tenant_a}' WHERE id='{alias}'"
    ))
    .await?;
    guard.up(&manager).await?;

    for (table, id, name, message) in [
        (
            "taxonomy_term_translations",
            translation,
            "fk_taxonomy_term_translations_tenant_term",
            "taxonomy translation tenant identity mismatch",
        ),
        (
            "taxonomy_term_aliases",
            alias,
            "fk_taxonomy_term_aliases_tenant_term",
            "taxonomy alias tenant identity mismatch",
        ),
    ] {
        assert_eq!(
            tenant(db, table, id).await?,
            tenant_a,
            "clean upgrade must preserve data"
        );
        let new_id = Uuid::new_v4();
        let insert = format!(
            "INSERT INTO {table} (id, term_id, tenant_id, locale, name, slug) VALUES ('{new_id}', '{term}', '{tenant_b}', 'fr', 'Fixture', 'other')"
        );
        assert_rejection(db, &insert, name, message).await;
        let update = format!("UPDATE {table} SET tenant_id = '{tenant_b}' WHERE id='{id}'");
        assert_rejection(db, &update, name, message).await;
        assert_eq!(tenant(db, table, id).await?, tenant_a);
        db.execute_unprepared(&format!("INSERT INTO {table} (id, term_id, tenant_id, locale, name, slug) VALUES ('{new_id}', '{term}', '{tenant_a}', 'fr', 'Fixture', 'other')")).await?;
        assert_eq!(tenant(db, table, new_id).await?, tenant_a);
    }
    let new_term = Uuid::new_v4();
    for parent_update in [
        format!("UPDATE taxonomy_terms SET tenant_id='{tenant_b}' WHERE id='{term}'"),
        format!("UPDATE taxonomy_terms SET id='{new_term}' WHERE id='{term}'"),
    ] {
        let error = db
            .execute_unprepared(&parent_update)
            .await
            .expect_err("localized owner identity must be restricted");
        match db.get_database_backend() {
            DbBackend::Postgres => {
                let (code, constraint, _) = db_error(&error);
                assert_eq!(code.as_deref(), Some("23503"));
                assert!(matches!(
                    constraint.as_deref(),
                    Some(
                        "fk_taxonomy_term_translations_tenant_term"
                            | "fk_taxonomy_term_aliases_tenant_term"
                    )
                ));
            }
            DbBackend::Sqlite => assert_eq!(
                db_error(&error).2.as_deref(),
                Some("taxonomy localized term identity is referenced")
            ),
            backend => panic!("unexpected backend {backend:?}"),
        }
    }
    assert_eq!(
        tenant(db, "taxonomy_term_translations", translation).await?,
        tenant_a
    );
    assert_eq!(tenant(db, "taxonomy_term_aliases", alias).await?, tenant_a);
    db.execute_unprepared(&format!("DELETE FROM taxonomy_terms WHERE id='{term}'"))
        .await?;
    for table in ["taxonomy_term_translations", "taxonomy_term_aliases"] {
        let count = db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                format!("SELECT COUNT(*) AS count FROM {table}"),
            ))
            .await?
            .expect("count")
            .try_get::<i64>("", "count")?;
        assert_eq!(count, 0, "existing cascade must remain intact");
    }
    guard.down(&manager).await?;
    Ok(())
}

async fn tenant(db: &DatabaseConnection, table: &str, id: Uuid) -> Result<Uuid, DbErr> {
    let text: String = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            format!("SELECT CAST(tenant_id AS TEXT) AS tenant_id FROM {table} WHERE id='{id}'"),
        ))
        .await?
        .expect("retained row")
        .try_get("", "tenant_id")?;
    Uuid::parse_str(&text).map_err(|error| DbErr::Custom(error.to_string()))
}

fn db_error(error: &DbErr) -> (Option<String>, Option<String>, Option<String>) {
    match error {
        DbErr::Exec(RuntimeErr::SqlxError(driver))
        | DbErr::Query(RuntimeErr::SqlxError(driver)) => {
            let database = driver.as_database_error().expect("database rejection");
            (
                database.code().map(|code| code.into_owned()),
                database.constraint().map(str::to_owned),
                Some(database.message().to_owned()),
            )
        }
        other => panic!("unexpected rejection {other}"),
    }
}

async fn assert_rejection(db: &DatabaseConnection, sql: &str, constraint: &str, message: &str) {
    let error = db
        .execute_unprepared(sql)
        .await
        .expect_err("foreign localized identity must be rejected");
    let (code, name, actual_message) = db_error(&error);
    match db.get_database_backend() {
        DbBackend::Postgres => {
            assert_eq!(code.as_deref(), Some("23503"));
            assert_eq!(name.as_deref(), Some(constraint));
        }
        DbBackend::Sqlite => assert_eq!(actual_message.as_deref(), Some(message)),
        backend => panic!("unexpected backend {backend:?}"),
    }
}
