use std::collections::BTreeMap;

use async_trait::async_trait;
use rustok_core::ModuleRuntimeExtensions;
use rustok_index::{
    FieldPath, FilterExpr, IndexQuery, IndexQueryScope, OrderDirection, OrderExpr, Pagination,
    materialize_index_schema_registry, materialize_index_source_registry,
    register_index_schema_source, register_index_source,
};
use rustok_index_ports::{
    EntityKey, EntityName, FieldCardinality, FieldName, IndexField, IndexMutation, IndexRecord,
    IndexSchema, IndexSource, IndexSourceError, IndexSourceFailure, IndexSourceLoadBatch,
    IndexSourceLoadRequest, IndexSourcePage, IndexSourceScanRequest, IndexValue, IndexValueType,
    LocaleMode, ModuleName, SchemaRef, SchemaVersion,
};
use uuid::Uuid;

struct ExternalSource(IndexMutation);

#[async_trait]
impl IndexSource for ExternalSource {
    async fn scan(
        &self,
        request: IndexSourceScanRequest,
    ) -> Result<IndexSourcePage, IndexSourceFailure> {
        // A provider can construct a valid page for the wrong request.
        // The host must still validate against the request it dispatched.
        let local_request = IndexSourceScanRequest::new(
            self.0.key().tenant_id,
            request.schema().clone(),
            None,
            request.limit(),
        )
        .unwrap();
        IndexSourcePage::new(&local_request, vec![self.0.clone()], None)
            .map_err(|_| IndexSourceFailure::permanent_internal_error())
    }

    async fn load(
        &self,
        request: IndexSourceLoadRequest,
    ) -> Result<IndexSourceLoadBatch, IndexSourceFailure> {
        IndexSourceLoadBatch::new(&request, vec![self.0.clone()])
            .map_err(|_| IndexSourceFailure::permanent_internal_error())
    }
}

#[tokio::test]
async fn host_accepts_an_external_source_field_without_domain_specific_engine_code() {
    let tenant = Uuid::new_v4();
    let module = "example-supplier";
    let field = FieldName::new("dispatch_minutes").unwrap();
    let schema = SchemaRef {
        module: ModuleName::new(module).unwrap(),
        entity: EntityName::new("offer").unwrap(),
        version: SchemaVersion::INITIAL,
    };
    let key = EntityKey {
        tenant_id: tenant,
        schema: schema.clone(),
        entity_id: Uuid::new_v4(),
        locale: None,
    };
    let mutation = IndexMutation::Upsert {
        event_id: Uuid::new_v4(),
        record: IndexRecord {
            key: key.clone(),
            source_version: 1,
            fields: BTreeMap::from([(field.clone(), IndexValue::Integer(25))]),
            links: vec![],
        },
    };

    let mut extensions = ModuleRuntimeExtensions::default();
    register_index_schema_source(
        &mut extensions,
        module,
        IndexSchema {
            reference: schema.clone(),
            locale_mode: LocaleMode::None,
            fields: vec![IndexField {
                name: field.clone(),
                value_type: IndexValueType::Integer,
                cardinality: FieldCardinality::One,
                nullable: false,
                selectable: true,
                filterable: true,
                sortable: true,
            }],
            links: vec![],
        },
    )
    .unwrap();
    register_index_source(
        &mut extensions,
        module,
        "example-supplier-primary",
        [schema.clone()],
        ExternalSource(mutation.clone()),
    )
    .unwrap();

    let sources = materialize_index_source_registry(&extensions)
        .unwrap()
        .unwrap();
    let page = sources
        .scan(IndexSourceScanRequest::new(tenant, schema.clone(), None, 10).unwrap())
        .await
        .unwrap();
    assert_eq!(page.mutations(), std::slice::from_ref(&mutation));
    let load = sources
        .load(IndexSourceLoadRequest::new(vec![key]).unwrap())
        .await
        .unwrap();
    assert_eq!(load.mutations(), page.mutations());

    let registry = materialize_index_schema_registry(&extensions)
        .unwrap()
        .unwrap();
    let registry = registry.registry();
    let IndexMutation::Upsert { record, .. } = mutation else {
        unreachable!("fixture upserts a record")
    };
    registry.validate_record(&record).unwrap();
    let path = FieldPath::new(field);
    let query = IndexQuery {
        scope: IndexQueryScope {
            tenant_id: tenant,
            locale: None,
        },
        schema: schema.clone(),
        fields: vec![path.clone()],
        filter: Some(FilterExpr::Gt(path.clone(), IndexValue::Integer(10))),
        order_by: vec![OrderExpr {
            field: path,
            direction: OrderDirection::Asc,
        }],
        pagination: Pagination::Cursor {
            first: 10,
            after: None,
        },
        include_exact_count: true,
    };
    registry.plan_query(&query).unwrap();

    let error = sources
        .scan(IndexSourceScanRequest::new(Uuid::new_v4(), schema, None, 10).unwrap())
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        IndexSourceError::ScanMutationScopeMismatch { position: 0 }
    ));
}

#[path = "support/postgres.rs"]
mod postgres;

mod materialized_offer {
    use super::*;
    use rustok_core::MigrationSource;
    use rustok_index::{
        CursorValidationError, IndexModule, IndexQueryExecutionError, IndexQueryPort,
        MutationDelivery, PostgresIndexQueryAdmissionCatalog, PostgresMutationStore,
        PostgresQueryBuildError, PostgresQueryEntityAdmission, PostgresQueryPageBuildError,
        PostgresSchemaRegistrationStore, materialize_postgres_index_query_runtime,
    };
    use sea_orm::{ConnectOptions, ConnectionTrait, Database, DbBackend, Statement};
    use sea_orm_migration::SchemaManager;

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    #[derive(Debug, thiserror::Error)]
    enum ReadError {
        #[error("offer query is not granted")]
        Denied,
        #[error("offer query is outside its input bounds")]
        Bounds,
        #[error(transparent)]
        Index(#[from] IndexQueryExecutionError),
    }

    #[derive(Debug)]
    struct OfferPage {
        offers: Vec<(Uuid, i64)>,
        total: u64,
        next: Option<String>,
    }

    // Only the trusted host supplies the tenant grant and schema. This fixture
    // publishes neither an arbitrary query nor a new production endpoint.
    async fn dispatchable_offers(
        port: &dyn IndexQueryPort,
        grant: Option<Uuid>,
        schema: &SchemaRef,
        within_minutes: i64,
        first: u32,
        after: Option<String>,
    ) -> Result<OfferPage, ReadError> {
        let tenant_id = grant
            .filter(|tenant| !tenant.is_nil())
            .ok_or(ReadError::Denied)?;
        if !(0..=10_080).contains(&within_minutes)
            || !(1..=50).contains(&first)
            || after
                .as_ref()
                .is_some_and(|cursor| cursor.len() > 64 * 1024)
        {
            return Err(ReadError::Bounds);
        }
        let minutes = FieldPath::new(FieldName::new("dispatch_minutes").unwrap());
        let page = port
            .execute_query(IndexQuery {
                scope: IndexQueryScope {
                    tenant_id,
                    locale: None,
                },
                schema: schema.clone(),
                fields: vec![minutes.clone()],
                filter: Some(FilterExpr::Lte(
                    minutes.clone(),
                    IndexValue::Integer(within_minutes),
                )),
                order_by: vec![OrderExpr {
                    field: minutes,
                    direction: OrderDirection::Asc,
                }],
                pagination: Pagination::Cursor { first, after },
                include_exact_count: true,
            })
            .await?;
        Ok(OfferPage {
            offers: page
                .items
                .into_iter()
                .map(|item| {
                    let [field] = item.fields.as_slice() else {
                        panic!("exactly one projected offer field")
                    };
                    let IndexValue::Integer(minutes) = field.value else {
                        panic!("integer dispatch minutes")
                    };
                    (item.entity_id, minutes)
                })
                .collect(),
            total: page.exact_count.expect("requested exact count"),
            next: page.next_cursor,
        })
    }

    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL test database"]
    async fn host_executes_scoped_native_offer_operation() -> TestResult {
        let url = postgres::database_url()?;
        let control = Database::connect(&url).await?;
        let ns = format!("rustok_native_offer_{}", Uuid::new_v4().simple());
        control
            .execute_unprepared(&format!("CREATE SCHEMA {ns}"))
            .await?;
        let scoped_ns = ns.clone();
        let result = tokio::spawn(async move {
            let mut opts = ConnectOptions::new(url);
            opts.max_connections(1).min_connections(1);
            let db = Database::connect(opts).await?;
            db.execute_unprepared(&format!("SET search_path TO {scoped_ns}"))
                .await?;
            verify(&db).await
        });
        // Keep cleanup outside the test task so it still runs after an assertion.
        let result = result.await;
        control
            .execute_unprepared(&format!("DROP SCHEMA {ns} CASCADE"))
            .await?;
        result?
    }

    async fn verify(db: &sea_orm::DatabaseConnection) -> TestResult {
        db.execute_unprepared(
            "CREATE TABLE tenants (id UUID PRIMARY KEY);
            CREATE TABLE fixture_offer_admission (
                tenant_id UUID NOT NULL, entity_id UUID NOT NULL, revision NUMERIC NOT NULL,
                active BOOLEAN NOT NULL, PRIMARY KEY (tenant_id, entity_id)
            );",
        )
        .await?;
        let manager = SchemaManager::new(db);
        for migration in IndexModule.migrations() {
            migration.up(&manager).await?;
        }

        let tenant = Uuid::from_u128(10);
        let other = Uuid::from_u128(20);
        for id in [tenant, other] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO tenants VALUES ($1)",
                [id.into()],
            ))
            .await?;
        }
        let owner = "example-supplier";
        let reference = SchemaRef {
            module: ModuleName::new(owner)?,
            entity: EntityName::new("offer")?,
            version: SchemaVersion::INITIAL,
        };
        let field = FieldName::new("dispatch_minutes")?;
        let schema = IndexSchema {
            reference: reference.clone(),
            locale_mode: LocaleMode::None,
            fields: vec![IndexField {
                name: field.clone(),
                value_type: IndexValueType::Integer,
                cardinality: FieldCardinality::One,
                nullable: false,
                selectable: true,
                filterable: true,
                sortable: true,
            }],
            links: vec![],
        };
        let mut extensions = ModuleRuntimeExtensions::default();
        register_index_schema_source(&mut extensions, owner, schema.clone())?;
        let schemas = materialize_index_schema_registry(&extensions)?.expect("supplier schema");
        extensions.insert(schemas.clone());

        let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
        admissions.register(
            owner,
            reference.clone(),
            PostgresQueryEntityAdmission::new(
                "EXISTS (SELECT 1 FROM fixture_offer_admission a
              WHERE a.tenant_id = {{entity}}.tenant_id AND a.entity_id = {{entity}}.entity_id
                AND a.active AND a.revision = {{entity}}.source_version)",
            )?,
        )?;
        extensions.insert(admissions);
        let port = materialize_postgres_index_query_runtime(&mut extensions, db.clone())?
            .expect("canonical runtime");
        let store = PostgresMutationStore::new(db.clone());
        for id in [tenant, other] {
            PostgresSchemaRegistrationStore::new(db.clone())
                .register(id, &schema)
                .await?;
        }
        let deliver = |tenant_id, entity_id, source_version, minutes| {
            MutationDelivery::from_event(
                owner,
                IndexMutation::Upsert {
                    event_id: Uuid::new_v4(),
                    record: IndexRecord {
                        key: EntityKey {
                            tenant_id,
                            schema: reference.clone(),
                            entity_id,
                            locale: None,
                        },
                        source_version,
                        fields: BTreeMap::from([(field.clone(), IndexValue::Integer(minutes))]),
                        links: vec![],
                    },
                },
            )
        };
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        let last = Uuid::from_u128(3);
        for (tenant_id, entity_id, minutes, active) in [
            (tenant, second, 15, true),
            (tenant, first, 15, true),
            (tenant, last, 30, true),
            (tenant, Uuid::from_u128(4), 31, true),
            (tenant, Uuid::from_u128(5), 1, false),
            (other, first, 1, true),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO fixture_offer_admission VALUES ($1, $2, 1, $3)",
                [tenant_id.into(), entity_id.into(), active.into()],
            ))
            .await?;
            store
                .apply(
                    schemas.registry(),
                    &deliver(tenant_id, entity_id, 1, minutes)?,
                )
                .await?;
        }

        let read = |grant, limit, first, after| {
            dispatchable_offers(&port, grant, &reference, limit, first, after)
        };
        assert!(matches!(
            read(None, 30, 2, None).await,
            Err(ReadError::Denied)
        ));
        assert!(matches!(
            read(Some(tenant), -1, 2, None).await,
            Err(ReadError::Bounds)
        ));
        assert!(matches!(
            read(Some(tenant), 30, 0, None).await,
            Err(ReadError::Bounds)
        ));
        assert!(matches!(
            read(Some(tenant), 30, 51, None).await,
            Err(ReadError::Bounds)
        ));

        let a = read(Some(tenant), 30, 1, None).await?;
        assert_eq!((a.offers, a.total), (vec![(first, 15)], 3));
        let cursor = a.next.expect("more matching offers");
        let b = read(Some(tenant), 30, 2, Some(cursor.clone())).await?;
        assert_eq!(
            (b.offers, b.total, b.next),
            (vec![(second, 15), (last, 30)], 3, None)
        );
        let foreign = read(Some(other), 30, 2, None).await?;
        assert_eq!((foreign.offers, foreign.total), (vec![(first, 1)], 1));
        assert!(matches!(
            read(Some(other), 30, 1, Some(cursor)).await,
            Err(ReadError::Index(IndexQueryExecutionError::Build(
                PostgresQueryPageBuildError::Query(PostgresQueryBuildError::Cursor(
                    CursorValidationError::QueryFingerprintMismatch
                ))
            )))
        ));

        db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "UPDATE fixture_offer_admission SET revision = 2 WHERE tenant_id = $1 AND entity_id = $2",
            [tenant.into(), first.into()])).await?;
        let stale = read(Some(tenant), 30, 50, None).await?;
        assert_eq!(
            (stale.offers, stale.total),
            (vec![(second, 15), (last, 30)], 2)
        );
        store
            .apply(schemas.registry(), &deliver(tenant, first, 2, 20)?)
            .await?;
        let fresh = read(Some(tenant), 30, 50, None).await?;
        assert_eq!(
            (fresh.offers, fresh.total),
            (vec![(second, 15), (first, 20), (last, 30)], 3)
        );
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE fixture_offer_admission SET active = FALSE WHERE tenant_id = $1",
            [tenant.into()],
        ))
        .await?;
        let withdrawn = read(Some(tenant), 30, 50, None).await?;
        assert_eq!(
            (withdrawn.offers, withdrawn.total, withdrawn.next),
            (vec![], 0, None)
        );
        Ok(())
    }
}
