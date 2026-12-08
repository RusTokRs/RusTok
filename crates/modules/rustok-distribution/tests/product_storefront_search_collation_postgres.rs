#![cfg(feature = "mod-product")]

use std::{env, error::Error};

use rustok_core::MigrationSource;
use rustok_index::IndexModule;
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement, Value,
};
use sea_orm_migration::{MigrationTrait, MigratorTrait, SchemaManager};
use uuid::Uuid;

const DATABASE_ENV: &str = "RUSTOK_PRODUCT_STOREFRONT_COLLATION_DATABASE_URL";
const TENANT_ID: Uuid = Uuid::from_u128(0x7100);
const PRODUCT_NEEDLE_UPPER: Uuid = Uuid::from_u128(0x7201);
const PRODUCT_NEEDLE_LOWER: Uuid = Uuid::from_u128(0x7202);
const PRODUCT_CAFE_NFC: Uuid = Uuid::from_u128(0x7203);
const PRODUCT_CAFE_NFD: Uuid = Uuid::from_u128(0x7204);
const PRODUCT_UNDERSCORE: Uuid = Uuid::from_u128(0x7205);
const PRODUCT_UNDERSCORE_WILDCARD: Uuid = Uuid::from_u128(0x7206);
const PRODUCT_PERCENT: Uuid = Uuid::from_u128(0x7207);
const PRODUCT_PERCENT_WILDCARD: Uuid = Uuid::from_u128(0x7208);
const PRODUCT_STRASSE_SHARP_S: Uuid = Uuid::from_u128(0x7209);
const PRODUCT_STRASSE_ASCII: Uuid = Uuid::from_u128(0x7210);
const PRODUCT_ISTANBUL_ASCII_UPPER: Uuid = Uuid::from_u128(0x7211);
const PRODUCT_ISTANBUL_ASCII_LOWER: Uuid = Uuid::from_u128(0x7212);
const PRODUCT_ISTANBUL_DOTTED_UPPER: Uuid = Uuid::from_u128(0x7213);
const PRODUCT_ISTANBUL_DOTLESS_LOWER: Uuid = Uuid::from_u128(0x7214);

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct ProductMigrator;

#[async_trait::async_trait]
impl MigratorTrait for ProductMigrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        rustok_product::migrations::migrations()
    }
}

struct TestDatabase {
    control: DatabaseConnection,
    query: DatabaseConnection,
    schema_name: String,
}

impl TestDatabase {
    async fn setup() -> TestResult<Option<Self>> {
        let Some(database_url) = database_url() else {
            #[allow(clippy::print_stderr)]
            {
                eprintln!(
                    "{DATABASE_ENV} is not set to a PostgreSQL URL; skipping Product Storefront collation packet"
                );
            }
            return Ok(None);
        };

        let control = connect(&database_url).await?;
        let suffix = Uuid::new_v4().simple().to_string();
        let schema_name = format!("rustok_product_storefront_collation_{suffix}");
        control
            .execute_unprepared(&format!(r#"CREATE SCHEMA "{schema_name}""#))
            .await?;
        let query = scoped_connection(
            &database_url,
            &schema_name,
            &format!("product_storefront_collation_{suffix}"),
        )
        .await?;
        create_product_migration_prerequisites(&query).await?;
        ProductMigrator::up(&query, None).await?;
        // Keep Index migrations in the retained packet so the database shape is compatible with the
        // same distribution evidence environment used by the owner-vs-shadow packets. The collation
        // probe itself intentionally compares the two exact LIKE expressions on the owner column.
        let manager = SchemaManager::new(&query);
        for migration in IndexModule.migrations() {
            migration.up(&manager).await?;
        }
        seed_titles(&query).await?;

        Ok(Some(Self {
            control,
            query,
            schema_name,
        }))
    }

    async fn cleanup(self) -> TestResult<()> {
        self.query.close().await?;
        self.control
            .execute_unprepared(&format!(
                r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#,
                self.schema_name
            ))
            .await?;
        self.control.close().await?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct LikeCase {
    label: &'static str,
    search: &'static str,
    expected_c_ids: &'static [Uuid],
}

const CASES: &[LikeCase] = &[
    LikeCase {
        label: "ASCII case-sensitive upper",
        search: "Needle",
        expected_c_ids: &[PRODUCT_NEEDLE_UPPER],
    },
    LikeCase {
        label: "ASCII case-sensitive lower",
        search: "needle",
        expected_c_ids: &[PRODUCT_NEEDLE_LOWER],
    },
    LikeCase {
        label: "Unicode NFC remains byte-distinct",
        search: "café",
        expected_c_ids: &[PRODUCT_CAFE_NFC],
    },
    LikeCase {
        label: "Unicode NFD remains byte-distinct",
        search: "cafe\u{301}",
        expected_c_ids: &[PRODUCT_CAFE_NFD],
    },
    LikeCase {
        label: "underscore wildcard",
        search: "A_B",
        expected_c_ids: &[PRODUCT_UNDERSCORE, PRODUCT_UNDERSCORE_WILDCARD],
    },
    LikeCase {
        label: "escaped underscore literal",
        search: r"A\_B",
        expected_c_ids: &[PRODUCT_UNDERSCORE],
    },
    LikeCase {
        label: "percent wildcard",
        search: "100%",
        expected_c_ids: &[PRODUCT_PERCENT, PRODUCT_PERCENT_WILDCARD],
    },
    LikeCase {
        label: "escaped percent literal",
        search: r"100\%",
        expected_c_ids: &[PRODUCT_PERCENT],
    },
    LikeCase {
        label: "sharp-s remains distinct from ASCII SS",
        search: "straße",
        expected_c_ids: &[PRODUCT_STRASSE_SHARP_S],
    },
    LikeCase {
        label: "ASCII SS remains distinct from sharp-s",
        search: "STRASSE",
        expected_c_ids: &[PRODUCT_STRASSE_ASCII],
    },
];

#[tokio::test]
async fn generic_like_default_vs_index_c_collation_matrix() -> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };

    let outcome = run_collation_matrix(&database.query).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

async fn run_collation_matrix(db: &DatabaseConnection) -> TestResult<()> {
    let collation = current_collation_profile(db).await?;
    // Product folds case and escapes wildcard input; generic Index LIKE does neither.
    for (search, expected_owner) in [
        ("Needle", &[PRODUCT_NEEDLE_UPPER, PRODUCT_NEEDLE_LOWER][..]),
        ("A_B", &[PRODUCT_UNDERSCORE][..]),
        ("100%", &[PRODUCT_PERCENT][..]),
    ] {
        let owner_ids = literal_owner_title_ids(db, search).await?;
        let generic_ids = title_like_ids(db, search, true).await?;
        assert_eq!(owner_ids, expected_owner);
        assert_ne!(
            owner_ids, generic_ids,
            "mismatched semantics for {search:?}"
        );
    }
    for case in CASES {
        let default_like_ids = title_like_ids(db, case.search, false).await?;
        let index_c_ids = title_like_ids(db, case.search, true).await?;
        assert_eq!(
            index_c_ids, case.expected_c_ids,
            "retained C-collation expectation changed for {}",
            case.label
        );
        if default_like_ids != index_c_ids {
            return Err(std::io::Error::other(format!(
                "Generic title LIKE collation mismatch for {} under {collation}: default={default_like_ids:?}, index-C={index_c_ids:?}",
                case.label,
            ))
            .into());
        }
    }
    // Shop names with dotted/dotless I reveal a real owner case-fold difference
    // that an ASCII-only probe misses. Keep the installed DB behavior visible in
    // this evidence without changing what the owner or generic Index promises.
    let owner_ids = literal_owner_title_ids(db, "istanbul").await?;
    let index_ids = title_like_ids(db, "istanbul", true).await?;
    assert_eq!(index_ids, [PRODUCT_ISTANBUL_ASCII_LOWER]);
    assert!(owner_ids.contains(&PRODUCT_ISTANBUL_ASCII_LOWER));
    let ascii_upper = owner_ids.contains(&PRODUCT_ISTANBUL_ASCII_UPPER);
    let dotted_upper = owner_ids.contains(&PRODUCT_ISTANBUL_DOTTED_UPPER);
    let dotless_lower = owner_ids.contains(&PRODUCT_ISTANBUL_DOTLESS_LOWER);
    #[allow(clippy::print_stdout)]
    {
        println!(
            "Storefront collation evidence: {collation}; owner istanbul ASCII-upper={ascii_upper} dotted-upper={dotted_upper} dotless-lower={dotless_lower}; index literal lowercase only",
        );
    }
    Ok(())
}

async fn title_like_ids(
    db: &DatabaseConnection,
    search: &str,
    explicit_c_collation: bool,
) -> TestResult<Vec<Uuid>> {
    let pattern = format!("%{search}%");
    let sql = if explicit_c_collation {
        r#"
SELECT translation.product_id
FROM product_translations translation
WHERE translation.tenant_id = $1
  AND (translation.title COLLATE "C") LIKE $2 ESCAPE E'\\'
ORDER BY translation.product_id ASC
"#
    } else {
        // Generic default-collation baseline, not Product Storefront search.
        r#"
SELECT translation.product_id
FROM product_translations translation
WHERE translation.tenant_id = $1
  AND translation.title LIKE $2
ORDER BY translation.product_id ASC
"#
    };
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            vec![TENANT_ID.into(), pattern.into()],
        ))
        .await?;
    rows.into_iter()
        .map(|row| row.try_get("", "product_id").map_err(Into::into))
        .collect()
}

async fn literal_owner_title_ids(db: &DatabaseConnection, search: &str) -> TestResult<Vec<Uuid>> {
    let pattern =
        rustok_product::services::catalog::helpers::product_title_substring_like_pattern(search);
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"
SELECT translation.product_id
FROM product_translations translation
WHERE translation.tenant_id = $1
  AND LOWER(translation.title) LIKE LOWER($2) ESCAPE '!'
ORDER BY translation.product_id ASC
"#,
            vec![TENANT_ID.into(), pattern.into()],
        ))
        .await?;
    rows.into_iter()
        .map(|row| row.try_get("", "product_id").map_err(Into::into))
        .collect()
}

async fn current_collation_profile(db: &DatabaseConnection) -> TestResult<String> {
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            r#"
SELECT
    current_setting('server_version') AS server_version,
    pg_encoding_to_char(d.encoding) AS encoding,
    d.datlocprovider::text AS provider,
    d.datcollate AS lc_collate,
    d.datctype AS lc_ctype,
    COALESCE(to_jsonb(d)->>'datlocale', to_jsonb(d)->>'daticulocale') AS provider_locale,
    d.datcollversion AS collation_version,
    pg_database_collation_actual_version(d.oid) AS actual_version
FROM pg_database d
WHERE d.datname = current_database()
"#,
        ))
        .await?
        .ok_or_else(|| std::io::Error::other("PostgreSQL collation profile returned no row"))?;
    let stored: Option<String> = row.try_get("", "collation_version")?;
    let actual: Option<String> = row.try_get("", "actual_version")?;
    let profile = format!(
        "PostgreSQL {} encoding={} provider={} lc_collate={} lc_ctype={} locale={:?} stored_version={stored:?} actual_version={actual:?}",
        row.try_get::<String>("", "server_version")?,
        row.try_get::<String>("", "encoding")?,
        row.try_get::<String>("", "provider")?,
        row.try_get::<String>("", "lc_collate")?,
        row.try_get::<String>("", "lc_ctype")?,
        row.try_get::<Option<String>>("", "provider_locale")?,
    );
    if stored != actual {
        return Err(std::io::Error::other(format!(
            "PostgreSQL collation version mismatch: {profile}"
        ))
        .into());
    }
    Ok(profile)
}

async fn create_product_migration_prerequisites(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(
        r#"
CREATE TABLE tenants (
    id UUID PRIMARY KEY
);
CREATE TABLE oauth_apps (
    id UUID PRIMARY KEY
);
CREATE TABLE channel_index_identity_generations (
    tenant_id UUID PRIMARY KEY,
    generation BIGINT NOT NULL CHECK (generation > 0)
);
"#,
    )
    .await?;
    let manager = SchemaManager::new(db);
    for migration in rustok_taxonomy::migrations::migrations() {
        migration.up(&manager).await?;
    }
    flex::cache_generation::create_field_definition_cache_generation_table(&manager).await?;
    Ok(())
}

async fn seed_titles(db: &DatabaseConnection) -> TestResult<()> {
    let products = [
        (PRODUCT_NEEDLE_UPPER, "Needle ASCII", "needle-upper"),
        (PRODUCT_NEEDLE_LOWER, "needle ascii", "needle-lower"),
        (PRODUCT_CAFE_NFC, "café", "cafe-nfc"),
        (PRODUCT_CAFE_NFD, "cafe\u{301}", "cafe-nfd"),
        (PRODUCT_UNDERSCORE, "A_B", "underscore-literal"),
        (PRODUCT_UNDERSCORE_WILDCARD, "AxB", "underscore-wildcard"),
        (PRODUCT_PERCENT, "100% real", "percent-literal"),
        (
            PRODUCT_PERCENT_WILDCARD,
            "100 percent real",
            "percent-wildcard",
        ),
        (PRODUCT_STRASSE_SHARP_S, "straße", "strasse-sharp-s"),
        (PRODUCT_STRASSE_ASCII, "STRASSE", "strasse-ascii"),
        (
            PRODUCT_ISTANBUL_ASCII_UPPER,
            "Istanbul",
            "istanbul-ascii-upper",
        ),
        (
            PRODUCT_ISTANBUL_ASCII_LOWER,
            "istanbul",
            "istanbul-ascii-lower",
        ),
        (
            PRODUCT_ISTANBUL_DOTTED_UPPER,
            "İstanbul",
            "istanbul-dotted-upper",
        ),
        (
            PRODUCT_ISTANBUL_DOTLESS_LOWER,
            "ıstanbul",
            "istanbul-dotless-lower",
        ),
    ];

    db.execute_unprepared(&format!("INSERT INTO tenants (id) VALUES ('{TENANT_ID}')"))
        .await?;
    for (offset, (product_id, title, handle)) in products.into_iter().enumerate() {
        let translation_id = Uuid::from_u128(0x7300_u128 + offset as u128 + 1);
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO products (id, tenant_id) VALUES ($1, $2)",
            vec![product_id.into(), TENANT_ID.into()],
        ))
        .await?;
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle) VALUES ($1, $2, $3, 'en', $4, $5)",
            vec![
                translation_id.into(),
                product_id.into(),
                TENANT_ID.into(),
                title.to_owned().into(),
                handle.to_owned().into(),
            ],
        ))
        .await?;
    }
    Ok(())
}

fn database_url() -> Option<String> {
    env::var(DATABASE_ENV)
        .ok()
        .filter(|url| url.starts_with("postgres://") || url.starts_with("postgresql://"))
}

async fn connect(database_url: &str) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(database_url.to_owned());
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    Ok(Database::connect(options).await?)
}

async fn scoped_connection(
    database_url: &str,
    schema_name: &str,
    application_name: &str,
) -> TestResult<DatabaseConnection> {
    let db = connect(database_url).await?;
    db.execute_unprepared(&format!(r#"SET search_path TO "{schema_name}""#))
        .await?;
    db.execute_unprepared(&format!("SET application_name TO '{application_name}'"))
        .await?;
    Ok(db)
}
