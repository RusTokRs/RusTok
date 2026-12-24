use rustok_test_utils::{
    assert_postgres_url, assert_valid_postgres_database_name, connect_postgres,
    create_postgres_database, postgres_database_url,
    postgres_fixture::{
        CleanupFailure, FixtureFailure, PostgresFixtureError, with_postgres_database,
    },
    unique_postgres_database_name,
};
use sea_orm_migration::{
    MigrationTrait, SchemaManager,
    prelude::MigratorTrait,
    sea_orm::{
        ConnectionTrait, DatabaseConnection, DbBackend, DbErr, RuntimeErr, Statement,
        TransactionTrait,
    },
};

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct ProductMigrator;

#[async_trait::async_trait]
impl MigratorTrait for ProductMigrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        rustok_product::migrations::migrations()
    }
}

#[tokio::test]
#[ignore = "requires explicit disposable PostgreSQL admin access"]
async fn product_category_closure_storage_supports_up_down_up() {
    if let Err(error) = run_product_category_closure_storage_lifecycle().await {
        panic!("Product Category closure storage lifecycle failed: {error}");
    }
}

async fn run_product_category_closure_storage_lifecycle() -> TestResult<()> {
    let admin_url = std::env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")?;
    assert_postgres_url(&admin_url);

    let database_name = match std::env::var("RUSTOK_MIGRATION_SMOKE_DB_NAME") {
        Ok(name) => name,
        Err(std::env::VarError::NotPresent) => {
            unique_postgres_database_name("rustok_cat34_product")
        }
        Err(error) => return Err(error.into()),
    };
    assert_valid_postgres_database_name(&database_name);
    let keep_database = match std::env::var("RUSTOK_MIGRATION_SMOKE_KEEP_DB") {
        Ok(value) if value == "1" => true,
        Ok(value) if value == "0" => false,
        Err(std::env::VarError::NotPresent) => false,
        Ok(_) => return Err("RUSTOK_MIGRATION_SMOKE_KEEP_DB must be 0 or 1".into()),
        Err(error) => return Err(error.into()),
    };

    // This is executed by the existing exact CAT-34 owner workflow, including
    // its explicit retained-database mode. Never probe by dropping a name.
    verify_retained_fixture_collision(&admin_url).await?;
    if keep_database {
        run_retained_lifecycle(&admin_url, &database_name).await
    } else {
        with_postgres_database(&admin_url, &database_name, |fixture| async move {
            check_cat34_lifecycle(&fixture.connection()).await
        })
        .await?;
        Ok(())
    }
}

/// Explicit retained mode is used for the workflow's post-test psql checks.
/// Unlike the normal supervisor it intentionally does not delete any database.
/// Log a safe name only after exclusive creation has actually succeeded.
async fn create_retained_database(
    admin_url: &str,
    name: &str,
) -> Result<(), PostgresFixtureError<DbErr>> {
    let admin = connect_postgres(admin_url)
        .await
        .map_err(|error| PostgresFixtureError {
            database_name: name.to_owned(),
            primary: Some(FixtureFailure::ConnectAdmin(error)),
            cleanup: Vec::new(),
        })?;
    let created = create_postgres_database(&admin, name).await;
    if created.is_ok() {
        #[allow(clippy::print_stderr)]
        {
            eprintln!("Keeping exclusively created CAT-34 Product migration database '{name}'");
        }
    }
    let primary = created.err().map(FixtureFailure::Create);
    let cleanup: Vec<_> = close_retained_connection(admin)
        .await
        .err()
        .map(CleanupFailure::CloseAdmin)
        .into_iter()
        .collect();
    if primary.is_none() && cleanup.is_empty() {
        Ok(())
    } else {
        Err(PostgresFixtureError {
            database_name: name.to_owned(),
            primary,
            cleanup,
        })
    }
}

async fn run_retained_lifecycle(admin_url: &str, name: &str) -> TestResult<()> {
    // Identify even an uncertain acquisition for operator recovery without
    // implying ownership or exposing the admin URL.
    #[allow(clippy::print_stderr)]
    {
        eprintln!("CAT-34 retained fixture candidate '{name}' (exclusive creation pending)");
    }
    create_retained_database(admin_url, name).await?;
    let db = connect_postgres(&postgres_database_url(admin_url, name))
        .await
        .map_err(
            |error| PostgresFixtureError::<Box<dyn std::error::Error + Send + Sync>> {
                database_name: name.to_owned(),
                primary: Some(FixtureFailure::ConnectDatabase(error)),
                cleanup: Vec::new(),
            },
        )?;
    let primary = check_cat34_lifecycle(&db)
        .await
        .err()
        .map(FixtureFailure::Work);
    let cleanup: Vec<_> = close_retained_connection(db)
        .await
        .err()
        .map(CleanupFailure::CloseDatabase)
        .into_iter()
        .collect();
    if primary.is_none() && cleanup.is_empty() {
        Ok(())
    } else {
        Err(PostgresFixtureError {
            database_name: name.to_owned(),
            primary,
            cleanup,
        }
        .into())
    }
}

async fn close_retained_connection(db: DatabaseConnection) -> Result<(), DbErr> {
    tokio::time::timeout(std::time::Duration::from_secs(5), db.close())
        .await
        .map_err(|_| DbErr::Custom("timed out closing retained fixture connection".into()))?
}

fn is_duplicate_database(error: &DbErr) -> bool {
    let driver = match error {
        DbErr::Exec(RuntimeErr::SqlxError(driver))
        | DbErr::Query(RuntimeErr::SqlxError(driver)) => driver,
        _ => return false,
    };
    driver
        .as_database_error()
        .and_then(|database| database.code())
        .as_deref()
        == Some("42P04")
}

async fn verify_retained_fixture_collision(admin_url: &str) -> TestResult<()> {
    let name = unique_postgres_database_name("rustok_cat34_collision");
    let collision_name = name.clone();
    let collision_admin = admin_url.to_owned();
    with_postgres_database(admin_url, &name, move |sentinel| async move {
        let db = sentinel.connection();
        db.execute_unprepared("CREATE TABLE fixture_sentinel (value INTEGER NOT NULL)")
            .await?;
        db.execute_unprepared("INSERT INTO fixture_sentinel VALUES (42)")
            .await?;
        let collision = create_retained_database(&collision_admin, &collision_name)
            .await
            .expect_err("retained fixture must refuse a pre-existing database");
        assert!(matches!(&collision.primary, Some(FixtureFailure::Create(error)) if is_duplicate_database(error)));
        assert!(collision.cleanup.is_empty());
        let row = db.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT value FROM fixture_sentinel",
        )).await?.ok_or("collision removed the sentinel row")?;
        assert_eq!(row.try_get::<i32>("", "value")?, 42);
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    }).await?;
    Ok(())
}

async fn check_cat34_lifecycle(db: &DatabaseConnection) -> TestResult<()> {
    create_product_migration_prerequisites(db).await?;

    // Pin this historical step by identity, not by today's moving migration head.
    let retirement_index = rustok_product::migrations::migrations()
        .iter()
        .position(|migration| {
            migration.name() == "m20260829_000020_retire_product_category_closure_storage"
        })
        .ok_or("Product plan must contain CAT-34")?;
    ProductMigrator::up(db, Some(retirement_index as u32))
        .await
        .map_err(|error| format!("Product migrations through CAT-33 failed: {error}"))?;
    assert_cat33_storage(db).await?;
    seed_cat33_category_tree(db).await?;

    ProductMigrator::up(db, Some(1))
        .await
        .map_err(|error| format!("CAT-34 apply failed: {error}"))?;
    assert_cat34_head(db).await?;

    ProductMigrator::down(db, Some(1))
        .await
        .map_err(|error| format!("CAT-34 rollback failed: {error}"))?;
    assert_cat33_storage(db).await?;
    assert_reconstructed_closure(db).await?;
    let pending = ProductMigrator::get_pending_migrations(db).await?;
    if pending.first().map(|migration| migration.name())
        != Some("m20260829_000020_retire_product_category_closure_storage")
    {
        let names = pending
            .iter()
            .map(|migration| migration.name().to_string())
            .collect::<Vec<_>>();
        return Err(format!(
            "CAT-34 rollback must expose CAT-34 as the next pending migration: {names:?}"
        )
        .into());
    }

    ProductMigrator::up(db, Some(1))
        .await
        .map_err(|error| format!("CAT-34 reapply failed: {error}"))?;
    assert_cat34_head(db).await?;
    let pending = ProductMigrator::get_pending_migrations(db).await?;
    if pending.iter().any(|migration| {
        migration.name() == "m20260829_000020_retire_product_category_closure_storage"
    }) {
        let names = pending
            .iter()
            .map(|migration| migration.name().to_string())
            .collect::<Vec<_>>();
        return Err(format!(
            "CAT-34 reapply must remove CAT-34 from pending migrations: {names:?}"
        )
        .into());
    }

    Ok(())
}

async fn create_product_migration_prerequisites(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(
        r#"
CREATE TABLE tenants (
    id UUID PRIMARY KEY
);
"#,
    )
    .await?;

    let manager = SchemaManager::new(db);
    let required_taxonomy_migration = "m20260822_000010_create_taxonomy_category_hierarchy";
    let mut taxonomy_hierarchy_ready = false;
    for migration in rustok_taxonomy::migrations::migrations() {
        let migration_name = migration.name().to_string();
        migration.up(&manager).await.map_err(|error| {
            format!("Taxonomy prerequisite migration {migration_name} failed: {error}")
        })?;
        if migration_name == required_taxonomy_migration {
            taxonomy_hierarchy_ready = true;
            break;
        }
    }
    if !taxonomy_hierarchy_ready {
        return Err(format!(
            "Product CAT-16 requires Taxonomy migration {required_taxonomy_migration}"
        )
        .into());
    }

    flex::cache_generation::create_field_definition_cache_generation_table(&manager).await?;
    Ok(())
}

async fn seed_cat33_category_tree(db: &DatabaseConnection) -> TestResult<()> {
    let transaction = db.begin().await?;
    transaction
        .execute_unprepared(
            r#"
INSERT INTO tenants (id)
VALUES ('41000000-0000-0000-0000-000000000001');

INSERT INTO catalog_categories (
    id, tenant_id, parent_id, code, slug, kind, path, level, position,
    is_active, rule_config, metadata
) VALUES
    (
        '41000000-0000-0000-0000-000000000010',
        '41000000-0000-0000-0000-000000000001',
        NULL,
        'cat34-root',
        'cat34-root',
        'structural',
        'cat34-root',
        0,
        0,
        TRUE,
        '{}'::jsonb,
        '{}'::jsonb
    ),
    (
        '41000000-0000-0000-0000-000000000011',
        '41000000-0000-0000-0000-000000000001',
        '41000000-0000-0000-0000-000000000010',
        'cat34-child',
        'cat34-child',
        'structural',
        'cat34-root/cat34-child',
        1,
        0,
        TRUE,
        '{}'::jsonb,
        '{}'::jsonb
    );

INSERT INTO catalog_category_closure (tenant_id, ancestor_id, descendant_id, depth) VALUES
    (
        '41000000-0000-0000-0000-000000000001',
        '41000000-0000-0000-0000-000000000010',
        '41000000-0000-0000-0000-000000000010',
        0
    ),
    (
        '41000000-0000-0000-0000-000000000001',
        '41000000-0000-0000-0000-000000000011',
        '41000000-0000-0000-0000-000000000011',
        0
    ),
    (
        '41000000-0000-0000-0000-000000000001',
        '41000000-0000-0000-0000-000000000010',
        '41000000-0000-0000-0000-000000000011',
        1
    );
"#,
        )
        .await?;
    transaction.commit().await?;
    Ok(())
}

async fn assert_cat33_storage(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(
        r#"
DO $$
BEGIN
    IF to_regclass('public.catalog_category_closure') IS NULL THEN
        RAISE EXCEPTION 'CAT-33 must expose catalog_category_closure';
    END IF;
    IF NOT EXISTS (
        SELECT 1
        FROM pg_trigger trigger
        JOIN pg_class relation ON relation.oid = trigger.tgrelid
        WHERE relation.relname = 'catalog_category_closure'
          AND trigger.tgname = 'trg_catalog_category_closure_validate_tree'
          AND NOT trigger.tgisinternal
    ) THEN
        RAISE EXCEPTION 'CAT-33 closure compatibility trigger is missing';
    END IF;
END;
$$;
"#,
    )
    .await?;
    Ok(())
}

async fn assert_cat34_head(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(
        r#"
DO $$
BEGIN
    IF to_regclass('public.catalog_category_closure') IS NOT NULL THEN
        RAISE EXCEPTION 'CAT-34 must retire catalog_category_closure';
    END IF;
    IF NOT EXISTS (
        SELECT 1
        FROM pg_trigger trigger
        JOIN pg_class relation ON relation.oid = trigger.tgrelid
        WHERE relation.relname = 'catalog_categories'
          AND trigger.tgname = 'trg_catalog_categories_validate_tree'
          AND NOT trigger.tgisinternal
    ) THEN
        RAISE EXCEPTION 'CAT-34 retained category cycle trigger is missing';
    END IF;
    IF EXISTS (
        SELECT 1
        FROM pg_get_functiondef('rustok_product_assert_category_tree()'::regprocedure) definition
        WHERE definition LIKE '%catalog_category_closure%'
    ) THEN
        RAISE EXCEPTION 'CAT-34 retained category-tree assertion must be closure-independent';
    END IF;
END;
$$;
"#,
    )
    .await?;
    Ok(())
}

async fn assert_reconstructed_closure(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(
        r#"
DO $$
BEGIN
    IF EXISTS (
        WITH expected(ancestor_id, descendant_id, depth) AS (
            VALUES
                ('41000000-0000-0000-0000-000000000010'::uuid, '41000000-0000-0000-0000-000000000010'::uuid, 0),
                ('41000000-0000-0000-0000-000000000011'::uuid, '41000000-0000-0000-0000-000000000011'::uuid, 0),
                ('41000000-0000-0000-0000-000000000010'::uuid, '41000000-0000-0000-0000-000000000011'::uuid, 1)
        ),
        actual AS (
            SELECT ancestor_id, descendant_id, depth
            FROM catalog_category_closure
            WHERE tenant_id = '41000000-0000-0000-0000-000000000001'::uuid
        )
        (SELECT * FROM expected EXCEPT SELECT * FROM actual)
        UNION ALL
        (SELECT * FROM actual EXCEPT SELECT * FROM expected)
    ) THEN
        RAISE EXCEPTION 'CAT-34 rollback did not reconstruct exact CAT-33 closure rows';
    END IF;
END;
$$;
"#,
    )
    .await?;
    Ok(())
}
