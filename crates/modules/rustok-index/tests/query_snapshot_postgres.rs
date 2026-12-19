#[path = "support/postgres.rs"]
mod postgres;

use std::{
    collections::BTreeMap,
    error::Error,
    sync::Arc,
    time::{Duration, Instant},
};

use rustok_core::MigrationSource;
use rustok_index::{
    EntityKey, EntityName, FieldCardinality, FieldName, FieldPath, IndexField, IndexModule,
    IndexMutation, IndexQuery, IndexQueryPage, IndexQueryPort, IndexQueryScope, IndexRecord,
    IndexSchema, IndexValue, IndexValueType, LocaleMode, ModuleName, MutationDelivery,
    OrderDirection, OrderExpr, Pagination, PostgresIndexQueryAdmissionCatalog,
    PostgresIndexQueryPort, PostgresMutationStore, PostgresQueryEntityAdmission,
    PostgresSchemaRegistrationStore, SchemaRef, SchemaRegistry, SchemaVersion,
};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
    TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const ORIGINAL_ID: Uuid = Uuid::from_u128(2);
const INSERTED_ID: Uuid = Uuid::from_u128(1);
const OWNER: &str = "query-snapshot-fixture";
const LOCK_KEY: &str = "hashtextextended(current_schema() || ':query-snapshot', 0)";

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn page_and_exact_count_share_snapshot_across_concurrent_insert() -> TestResult<()> {
    let url = postgres::database_url()?;
    let control = Database::connect(&url).await?;
    let namespace = format!("rustok_index_query_snapshot_{}", Uuid::new_v4().simple());
    control
        .execute_unprepared(&format!("CREATE SCHEMA {namespace}"))
        .await?;
    let result = verify_snapshot(&url, &namespace).await;
    control
        .execute_unprepared(&format!("DROP SCHEMA {namespace} CASCADE"))
        .await?;
    let (page, fresh) = result?;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].entity_id, ORIGINAL_ID);
    assert_eq!(page.exact_count, Some(1));
    assert!(!page.has_more && page.next_cursor.is_none());

    assert_eq!(fresh.items.len(), 1);
    assert_eq!(fresh.items[0].entity_id, INSERTED_ID);
    assert_eq!(fresh.exact_count, Some(2));
    assert!(fresh.has_more && fresh.next_cursor.is_some());
    Ok(())
}

async fn verify_snapshot(
    url: &str,
    namespace: &str,
) -> TestResult<(IndexQueryPage, IndexQueryPage)> {
    let read_db = scoped_connection(url, namespace).await?;
    // Do not let a test database's stronger default hide a missing snapshot setup.
    read_db
        .execute_unprepared("SET default_transaction_isolation = 'read committed'")
        .await?;
    let write_db = scoped_connection(url, namespace).await?;
    let tenant_id = Uuid::new_v4();
    write_db
        .execute_unprepared(&format!(
            "CREATE TABLE tenants (id uuid PRIMARY KEY); INSERT INTO tenants VALUES ('{tenant_id}')"
        ))
        .await?;
    let manager = SchemaManager::new(&write_db);
    for migration in IndexModule.migrations() {
        migration.up(&manager).await?;
    }
    write_db
        .execute_unprepared(&format!(
            "CREATE FUNCTION fixture_query_gate(uuid) RETURNS boolean
             LANGUAGE plpgsql VOLATILE STRICT AS $$
             BEGIN
                PERFORM pg_advisory_xact_lock_shared({LOCK_KEY});
                RETURN TRUE;
             END;
             $$"
        ))
        .await?;

    let name = FieldName::new("id")?;
    let reference = SchemaRef {
        module: ModuleName::new(OWNER)?,
        entity: EntityName::new("item")?,
        version: SchemaVersion::INITIAL,
    };
    let schema = IndexSchema {
        reference: reference.clone(),
        locale_mode: LocaleMode::None,
        fields: vec![IndexField {
            name: name.clone(),
            value_type: IndexValueType::Uuid,
            cardinality: FieldCardinality::One,
            nullable: false,
            selectable: true,
            filterable: true,
            sortable: true,
        }],
        links: vec![],
    };
    let mut registry = SchemaRegistry::new();
    registry.register(schema.clone())?;
    PostgresSchemaRegistrationStore::new(write_db.clone())
        .register(tenant_id, &schema)
        .await?;
    let registry = Arc::new(registry);
    let store = PostgresMutationStore::new(write_db.clone());
    let delivery = |entity_id| {
        MutationDelivery::from_event(
            OWNER,
            IndexMutation::Upsert {
                event_id: Uuid::new_v4(),
                record: IndexRecord {
                    key: EntityKey {
                        tenant_id,
                        schema: reference.clone(),
                        entity_id,
                        locale: None,
                    },
                    source_version: 1,
                    fields: BTreeMap::from([(name.clone(), IndexValue::Uuid(entity_id))]),
                    links: vec![],
                },
            },
        )
    };
    store.apply(&registry, &delivery(ORIGINAL_ID)?).await?;
    let insertion = delivery(INSERTED_ID)?;

    let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
    admissions.register(
        OWNER,
        reference.clone(),
        PostgresQueryEntityAdmission::new("fixture_query_gate({{entity}}.entity_id)")?,
    )?;
    let reader_pid: i32 = read_db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await?
        .ok_or("missing reader backend PID")?
        .try_get("", "pid")?;
    let port = PostgresIndexQueryPort::with_admissions(read_db, registry.clone(), admissions);
    let field = FieldPath::new(name);
    let query = IndexQuery {
        scope: IndexQueryScope {
            tenant_id,
            locale: None,
        },
        schema: reference,
        fields: vec![field.clone()],
        filter: None,
        order_by: vec![OrderExpr {
            field,
            direction: OrderDirection::Asc,
        }],
        pagination: Pagination::Cursor {
            first: 1,
            after: None,
        },
        include_exact_count: true,
    };

    let writer = write_db.begin().await?;
    writer
        .execute_unprepared(&format!("SELECT pg_advisory_xact_lock({LOCK_KEY})"))
        .await?;
    let in_flight_query = query.clone();
    let (page, ()) = tokio::try_join!(
        async {
            Ok::<_, Box<dyn Error + Send + Sync>>(
                port.execute_query_from_snapshot(
                    Instant::now() + Duration::from_secs(10),
                    move |_| Box::pin(async move { Ok(in_flight_query) }),
                )
                .await?,
            )
        },
        async {
            // PostgreSQL confirms that the page's admission is actually waiting.
            // Commit then, before the later count statement can take its snapshot.
            let blocked = Statement::from_string(
                DbBackend::Postgres,
                format!("SELECT pg_backend_pid() = ANY(pg_blocking_pids({reader_pid})) AS blocked"),
            );
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let row = writer
                        .query_one_raw(blocked.clone())
                        .await?
                        .ok_or("missing lock probe")?;
                    if row.try_get::<bool>("", "blocked")? {
                        return Ok::<_, Box<dyn Error + Send + Sync>>(());
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await??;
            store
                .apply_in_transaction(&writer, &registry, &insertion)
                .await?;
            writer.commit().await?;
            Ok(())
        },
    )?;

    let fresh = port.execute_query(query).await?;
    Ok((page, fresh))
}

async fn scoped_connection(url: &str, namespace: &str) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(url.to_owned());
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;
    db.execute_unprepared(&format!("SET search_path TO {namespace}"))
        .await?;
    Ok(db)
}
