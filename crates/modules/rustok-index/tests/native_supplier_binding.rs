#[path = "fixtures/native-offer-supplier/src/lib.rs"]
mod supplier;

use rustok_core::ModuleRuntimeExtensions;
use rustok_index::{
    FieldPath, FilterExpr, IndexQuery, IndexQueryScope, IndexSchemaSourceError, OrderDirection,
    OrderExpr, Pagination, QueryValidationError, RecordValidationError, SchemaRegistryError,
    materialize_index_schema_registry, materialize_index_source_registry,
    register_index_schema_source, register_index_source,
};
use rustok_index_ports::{
    FieldName, IndexMutation, IndexSchema, IndexSourceError, IndexSourceLoadRequest,
    IndexSourceScanRequest, IndexValue, IndexValueType, LinkName, SchemaVersion,
};
use supplier::{OWNER, Supplier, schemas};
use uuid::Uuid;

const SOURCE: &str = "example-supplier-replay";
const TENANT: Uuid = Uuid::from_u128(10);

fn register_schemas(schemas: impl IntoIterator<Item = IndexSchema>) -> ModuleRuntimeExtensions {
    let mut extensions = ModuleRuntimeExtensions::default();
    for schema in schemas {
        register_index_schema_source(&mut extensions, OWNER, schema).unwrap();
    }
    extensions
}

#[tokio::test]
async fn trusted_host_binds_the_supplier_relation_and_validates_replay() {
    let [offer, profile] = schemas();
    let mut extensions = register_schemas([offer.clone(), profile.clone()]);
    register_index_source(
        &mut extensions,
        OWNER,
        SOURCE,
        [offer.reference.clone(), profile.reference.clone()],
        Supplier::new(TENANT),
    )
    .unwrap();

    let shared = materialize_index_schema_registry(&extensions)
        .unwrap()
        .unwrap();
    let registry = shared.registry();
    let sources = materialize_index_source_registry(&extensions)
        .unwrap()
        .unwrap();
    assert_eq!(registry.len(), 2);
    assert_eq!(sources.len(), 1);
    for schema in [&offer, &profile] {
        assert_eq!(
            registry.get(&schema.reference).unwrap().fingerprint,
            schema.fingerprint().unwrap()
        );
        let descriptor = sources.source_for_schema(&schema.reference).unwrap();
        assert_eq!(
            (descriptor.owner_module(), descriptor.source_name()),
            (OWNER, SOURCE)
        );
    }
    let link = LinkName::new("dispatch_profile").unwrap();
    let path = registry
        .resolve_path(&offer.reference, &profile.reference)
        .unwrap();
    assert_eq!(path.len(), 1);
    assert_eq!(path[0].link, link);

    let offer_page = sources
        .scan(IndexSourceScanRequest::new(TENANT, offer.reference.clone(), None, 1).unwrap())
        .await
        .unwrap();
    let [mutation @ IndexMutation::Upsert { record, .. }] = offer_page.mutations() else {
        panic!("one offer upsert");
    };
    registry.validate_mutation(mutation).unwrap();
    let profile_page = sources
        .scan(IndexSourceScanRequest::new(TENANT, profile.reference.clone(), None, 1).unwrap())
        .await
        .unwrap();
    let [target] = profile_page.mutations() else {
        panic!("one profile mutation")
    };
    registry.validate_mutation(target).unwrap();
    assert_eq!(record.links[0].targets[0].entity_id, target.key().entity_id);
    let load = IndexSourceLoadRequest::new(vec![target.key().clone()]).unwrap();
    assert_eq!(
        sources.load(load).await.unwrap().mutations(),
        profile_page.mutations()
    );

    let mut invalid = record.clone();
    let mut extra = invalid.links[0].targets[0].clone();
    extra.entity_id = Uuid::from_u128(3);
    invalid.links[0].targets.push(extra);
    assert!(matches!(registry.validate_record(&invalid),
        Err(RecordValidationError::LinkCardinalityExceeded { link: rejected, .. }) if rejected == link));

    let dispatch = FieldPath::new(FieldName::new("dispatch_minutes").unwrap());
    let mut query = IndexQuery {
        scope: IndexQueryScope {
            tenant_id: TENANT,
            locale: None,
        },
        schema: offer.reference.clone(),
        fields: vec![
            dispatch,
            FieldPath::linked([link], FieldName::new("id").unwrap()),
        ],
        filter: None,
        order_by: vec![],
        pagination: Pagination::Cursor {
            first: 10,
            after: None,
        },
        include_exact_count: true,
    };
    // This is a trusted host plan, not an added projection for dispatchable_offers.
    registry.plan_query(&query).unwrap();
    let internal = FieldName::new("dispatch_profile_id").unwrap();
    let hidden = FieldPath::new(internal.clone());
    query.fields.push(hidden.clone());
    assert!(matches!(registry.validate_query(&query),
        Err(QueryValidationError::FieldNotSelectable { field, .. }) if field == internal));
    query.fields.pop();
    query.filter = Some(FilterExpr::Eq(
        hidden.clone(),
        IndexValue::Uuid(target.key().entity_id),
    ));
    assert!(matches!(registry.validate_query(&query),
        Err(QueryValidationError::FieldNotFilterable { field, .. }) if field == internal));
    query.filter = None;
    query.order_by.push(OrderExpr {
        field: hidden,
        direction: OrderDirection::Asc,
    });
    assert!(matches!(registry.validate_query(&query),
        Err(QueryValidationError::FieldNotSortable { field, .. }) if field == internal));
}

#[test]
fn rejects_incomplete_and_incompatible_relation_schemas_at_materialization() {
    let [offer, mut profile] = schemas();
    let expected = profile.reference.clone();
    let incomplete = register_schemas([offer.clone()]);
    assert!(matches!(materialize_index_schema_registry(&incomplete),
        Err(IndexSchemaSourceError::Registry(SchemaRegistryError::UnknownTargetSchema { target, .. }))
            if target == expected));
    profile.fields[0].value_type = IndexValueType::Integer;
    let incompatible = register_schemas([offer, profile]);
    assert!(matches!(
        materialize_index_schema_registry(&incompatible),
        Err(IndexSchemaSourceError::Registry(
            SchemaRegistryError::LinkFieldTypeMismatch { .. }
        ))
    ));
}

#[test]
fn rejects_duplicate_owner_and_in_place_schema_fingerprint_change() {
    let [offer, profile] = schemas();
    let mut extensions = register_schemas([offer.clone(), profile]);
    assert!(matches!(
        register_index_schema_source(&mut extensions, "other-supplier", offer.clone()),
        Err(IndexSchemaSourceError::DuplicateSchemaOwner { existing_owner, incoming_owner, .. })
            if existing_owner == OWNER && incoming_owner == "other-supplier"
    ));
    let shared = materialize_index_schema_registry(&extensions)
        .unwrap()
        .unwrap();
    let mut registry = rustok_index::SchemaRegistry::new();
    registry
        .register_batch(shared.registry().iter().map(|entry| entry.schema.clone()))
        .unwrap();
    let reference = offer.reference.clone();
    let original = offer.fingerprint().unwrap();
    let mut changed = offer;
    changed.fields[0].sortable = false;
    assert!(matches!(
        registry.register(changed),
        Err(SchemaRegistryError::VersionConflict { existing, incoming, .. })
            if existing == original && incoming != existing
    ));
    assert_eq!(registry.get(&reference).unwrap().fingerprint, original);
}

#[test]
fn rejects_wrong_replay_owner_and_unpublished_schema_version() {
    let [offer, profile] = schemas();
    let mut wrong_owner = register_schemas([offer.clone(), profile.clone()]);
    register_index_source(
        &mut wrong_owner,
        "other-supplier",
        SOURCE,
        [offer.reference.clone()],
        Supplier::new(TENANT),
    )
    .unwrap();
    assert!(matches!(
        materialize_index_source_registry(&wrong_owner),
        Err(IndexSourceError::SourceSchemaOwnerMismatch { schema_owner, source_owner, .. })
            if schema_owner == OWNER && source_owner == "other-supplier"
    ));

    let mut newer = offer.reference.clone();
    newer.version = SchemaVersion::new(2);
    let mut unpublished = register_schemas([offer, profile]);
    register_index_source(
        &mut unpublished,
        OWNER,
        SOURCE,
        [newer.clone()],
        Supplier::new(TENANT),
    )
    .unwrap();
    assert!(matches!(
        materialize_index_source_registry(&unpublished),
        Err(IndexSourceError::UnpublishedSourceSchema { schema, .. }) if schema == newer
    ));
}

#[path = "support/native_offer.rs"]
mod native_offer;
#[path = "support/postgres.rs"]
mod postgres;

mod materialized_relation {
    use super::*;
    use native_offer::{ReadError, dispatchable_offers};
    use rustok_core::MigrationSource;
    use rustok_index::{
        CursorValidationError, IndexModule, IndexProjectedValue, IndexQueryExecutionError,
        IndexQueryItem, IndexQueryPage, IndexQueryPort, IndexRelationIdentity,
        MutationApplyOutcome, MutationDelivery, PersistedSchemaReadinessFailure,
        PostgresIndexQueryAdmissionCatalog, PostgresMutationStore, PostgresQueryBuildError,
        PostgresQueryEntityAdmission, PostgresQueryPageBuildError, PostgresSchemaRegistrationStore,
        SchemaRegistrationError, SharedIndexQueryRuntime, SourceRefreshBatchError,
        materialize_postgres_index_query_runtime,
    };
    use rustok_index_ports::{IndexRecord, derive_index_schema_source_event_id};
    use sea_orm::{
        ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
    };
    use sea_orm_migration::SchemaManager;

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;
    const OTHER: Uuid = Uuid::from_u128(20);
    const OFFER: Uuid = Uuid::from_u128(1);
    const PROFILE: Uuid = Uuid::from_u128(2);
    const SECOND: Uuid = Uuid::from_u128(3);
    const STALE: Uuid = Uuid::from_u128(4);

    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL test database"]
    async fn host_executes_the_portable_supplier_relation() -> TestResult {
        let url = postgres::database_url()?;
        let control = Database::connect(&url).await?;
        let namespace = format!("rustok_native_supplier_{}", Uuid::new_v4().simple());
        control
            .execute_unprepared(&format!("CREATE SCHEMA {namespace}"))
            .await?;
        let scoped = namespace.clone();
        let result = tokio::spawn(async move {
            let mut options = ConnectOptions::new(url);
            options
                .min_connections(1)
                .max_connections(1)
                .set_schema_search_path(scoped);
            let db = Database::connect(options.clone()).await?;
            verify(&db, options).await
        })
        .await;
        control
            .execute_unprepared(&format!("DROP SCHEMA {namespace} CASCADE"))
            .await?;
        result?
    }

    async fn set_admission(
        db: &DatabaseConnection,
        record: &IndexRecord,
        revision: i64,
        active: bool,
    ) -> TestResult {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO fixture_supplier_admission VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (tenant_id, kind, entity_id) DO UPDATE
             SET revision = EXCLUDED.revision, active = EXCLUDED.active",
            [
                record.key.tenant_id.into(),
                record.key.schema.entity.as_str().into(),
                record.key.entity_id.into(),
                revision.into(),
                active.into(),
            ],
        ))
        .await?;
        Ok(())
    }

    // Additional lifecycle inputs are test controls, not changes to the portable supplier.
    fn upsert(record: IndexRecord) -> MutationDelivery {
        let event_id = derive_index_schema_source_event_id(
            OWNER,
            record.key.tenant_id,
            &record.key.schema,
            record.key.entity_id,
            record.key.locale.as_ref(),
            record.source_version,
        )
        .unwrap();
        MutationDelivery::from_event(OWNER, IndexMutation::Upsert { event_id, record }).unwrap()
    }

    fn assert_page(
        page: IndexQueryPage,
        rows: &[(Uuid, i64, Option<Uuid>)],
        count: u64,
        more: bool,
    ) {
        let relation = LinkName::new("dispatch_profile").unwrap();
        let expected: Vec<_> = rows
            .iter()
            .map(|&(entity_id, minutes, target)| IndexQueryItem {
                entity_id,
                relations: vec![IndexRelationIdentity {
                    path: vec![relation.clone()],
                    entity_id: target,
                    locale: None,
                }],
                fields: vec![
                    IndexProjectedValue {
                        path: FieldPath::new(FieldName::new("dispatch_minutes").unwrap()),
                        value: IndexValue::Integer(minutes),
                    },
                    IndexProjectedValue {
                        path: FieldPath::linked([relation.clone()], FieldName::new("id").unwrap()),
                        value: target.map_or(IndexValue::Null, IndexValue::Uuid),
                    },
                ],
                nested_relations: vec![],
            })
            .collect();
        assert_eq!(page.items, expected);
        assert_eq!(page.exact_count, Some(count));
        assert_eq!(page.has_more, more);
        assert_eq!(page.next_cursor.is_some(), more);
    }

    async fn verify(db: &DatabaseConnection, options: ConnectOptions) -> TestResult {
        db.execute_unprepared(
            "CREATE TABLE tenants (id UUID PRIMARY KEY);
             CREATE TABLE fixture_supplier_admission (
                tenant_id UUID NOT NULL, kind TEXT NOT NULL, entity_id UUID NOT NULL,
                revision NUMERIC NOT NULL, active BOOLEAN NOT NULL,
                PRIMARY KEY (tenant_id, kind, entity_id)
             );",
        )
        .await?;
        let manager = SchemaManager::new(db);
        for migration in IndexModule.migrations() {
            migration.up(&manager).await?;
        }
        let [offer, profile] = schemas();
        let mut extensions = register_schemas([offer.clone(), profile.clone()]);
        register_index_source(
            &mut extensions,
            OWNER,
            SOURCE,
            [offer.reference.clone(), profile.reference.clone()],
            Supplier::new(TENANT),
        )?;
        let schemas = materialize_index_schema_registry(&extensions)?.expect("supplier schemas");
        let source = materialize_index_source_registry(&extensions)?.expect("supplier source");
        extensions.insert(schemas.clone());

        let registrations = PostgresSchemaRegistrationStore::new(db.clone());
        let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
        for tenant in [TENANT, OTHER] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO tenants VALUES ($1)",
                [tenant.into()],
            ))
            .await?;
            for schema in [&offer, &profile] {
                registrations.register(tenant, schema).await?;
            }
        }
        for schema in [&offer, &profile] {
            let kind = schema.reference.entity.as_str();
            admissions.register(
                OWNER,
                schema.reference.clone(),
                PostgresQueryEntityAdmission::new(format!(
                    "EXISTS (SELECT 1 FROM fixture_supplier_admission a
                 WHERE a.tenant_id = {{{{entity}}}}.tenant_id
                   AND a.kind = '{kind}' AND a.entity_id = {{{{entity}}}}.entity_id
                   AND a.active AND a.revision = {{{{entity}}}}.source_version)"
                ))?,
            )?;
        }
        extensions.insert(admissions);
        let port = materialize_postgres_index_query_runtime(&mut extensions, db.clone())?
            .expect("canonical query runtime");
        let store = PostgresMutationStore::new(db.clone());
        let registry = schemas.registry();

        let scan = source
            .scan(IndexSourceScanRequest::new(
                TENANT,
                offer.reference.clone(),
                None,
                1,
            )?)
            .await?;
        let [
            offer_mutation @ IndexMutation::Upsert {
                record: original, ..
            },
        ] = scan.mutations()
        else {
            panic!("supplier emits one offer");
        };
        let target_scan = source
            .scan(IndexSourceScanRequest::new(
                TENANT,
                profile.reference.clone(),
                None,
                1,
            )?)
            .await?;
        let [target] = target_scan.mutations() else {
            panic!("supplier emits one target");
        };
        let load = source
            .load(IndexSourceLoadRequest::new(vec![target.key().clone()])?)
            .await?;
        assert_eq!(load.mutations(), target_scan.mutations());
        let [profile_mutation @ IndexMutation::Upsert { record: target, .. }] = load.mutations()
        else {
            panic!("supplier loads one profile");
        };
        for (mutation, record) in [(offer_mutation, original), (profile_mutation, target)] {
            set_admission(db, record, 1, true).await?;
            let delivery = MutationDelivery::from_event(OWNER, mutation.clone())?;
            assert_eq!(
                store.apply(registry, &delivery).await?,
                MutationApplyOutcome::Applied { source_version: 1 }
            );
            assert_eq!(
                store.apply(registry, &delivery).await?,
                MutationApplyOutcome::Duplicate { source_version: 1 }
            );
        }

        let dispatch = FieldName::new("dispatch_minutes")?;
        for (id, minutes, admitted_revision) in [(SECOND, 35, 1), (STALE, 1, 2)] {
            let mut record = original.clone();
            record.key.entity_id = id;
            record
                .fields
                .insert(dispatch.clone(), IndexValue::Integer(minutes));
            set_admission(db, &record, admitted_revision, true).await?;
            store.apply(registry, &upsert(record)).await?;
        }
        for record in [target, original] {
            let mut foreign = record.clone();
            foreign.key.tenant_id = OTHER;
            set_admission(db, &foreign, 1, true).await?;
            store.apply(registry, &upsert(foreign)).await?;
        }

        // Publishing the supplier's source does not supply a read grant. The
        // typed reference still exposes only offer IDs and dispatch minutes.
        let read = |grant| dispatchable_offers(&port, grant, &offer.reference, 35, 1, None);
        assert!(matches!(read(None).await, Err(ReadError::Denied)));
        let allowed = read(Some(TENANT)).await?;
        assert_eq!((allowed.offers, allowed.total), (vec![(OFFER, 25)], 2));
        let original_cursor = allowed.next.expect("another admitted offer");

        // The richer relation query is deliberately a trusted host-only probe.
        let linked = FieldPath::linked([LinkName::new("dispatch_profile")?], FieldName::new("id")?);
        let minutes = FieldPath::new(dispatch);
        let query = |tenant_id, after, filter: bool| IndexQuery {
            scope: IndexQueryScope {
                tenant_id,
                locale: None,
            },
            schema: offer.reference.clone(),
            fields: vec![minutes.clone(), linked.clone()],
            filter: filter.then(|| FilterExpr::Eq(linked.clone(), IndexValue::Uuid(PROFILE))),
            order_by: vec![OrderExpr {
                field: minutes.clone(),
                direction: OrderDirection::Asc,
            }],
            pagination: Pagination::Cursor { first: 1, after },
            include_exact_count: true,
        };
        let first = port.execute_query(query(TENANT, None, true)).await?;
        let cursor = first.next_cursor.clone().expect("second admitted offer");
        assert_page(first, &[(OFFER, 25, Some(PROFILE))], 2, true);
        let second = port
            .execute_query(query(TENANT, Some(cursor.clone()), true))
            .await?;
        assert_page(second, &[(SECOND, 35, Some(PROFILE))], 2, false);
        assert!(matches!(
            port.execute_query(query(OTHER, Some(cursor), true)).await,
            Err(IndexQueryExecutionError::Build(
                PostgresQueryPageBuildError::Query(PostgresQueryBuildError::Cursor(
                    CursorValidationError::QueryFingerprintMismatch
                ))
            ))
        ));

        // Advance the target's authoritative revision without touching its
        // indexed copy. A matching foreign profile must not fill the gap.
        set_admission(db, target, 2, true).await?;
        assert_page(
            port.execute_query(query(TENANT, None, true)).await?,
            &[],
            0,
            false,
        );
        assert_page(
            port.execute_query(query(TENANT, None, false)).await?,
            &[(OFFER, 25, None)],
            2,
            true,
        );
        assert_page(
            port.execute_query(query(OTHER, None, true)).await?,
            &[(OFFER, 25, Some(PROFILE))],
            1,
            false,
        );

        let mut latest = target.clone();
        latest.source_version = 2;
        assert_eq!(
            store.apply(registry, &upsert(latest)).await?,
            MutationApplyOutcome::Applied { source_version: 2 }
        );
        assert_page(
            port.execute_query(query(TENANT, None, true)).await?,
            &[(OFFER, 25, Some(PROFILE))],
            2,
            true,
        );
        set_admission(db, target, 2, false).await?;
        let old_delivery = MutationDelivery::from_event(OWNER, profile_mutation.clone())?;
        assert_eq!(
            store.apply(registry, &old_delivery).await?,
            MutationApplyOutcome::Duplicate { source_version: 1 }
        );
        assert_page(
            port.execute_query(query(TENANT, None, true)).await?,
            &[],
            0,
            false,
        );
        assert_page(
            port.execute_query(query(TENANT, None, false)).await?,
            &[(OFFER, 25, None)],
            2,
            true,
        );

        set_admission(db, original, 1, false).await?;
        let remaining = read(Some(TENANT)).await?;
        assert_eq!(
            (remaining.offers, remaining.total, remaining.next),
            (vec![(SECOND, 35)], 1, None)
        );
        verify_supersession(
            db,
            options,
            &offer,
            &profile,
            original,
            (&port, original_cursor),
        )
        .await
    }
    fn compose_version(
        db: &DatabaseConnection,
        offer: &IndexSchema,
        profile: &IndexSchema,
    ) -> Result<SharedIndexQueryRuntime, Box<dyn std::error::Error + Send + Sync>> {
        let mut extensions = register_schemas([offer.clone(), profile.clone()]);
        let schemas = materialize_index_schema_registry(&extensions)?.expect("published schemas");
        extensions.insert(schemas);
        let mut catalog = PostgresIndexQueryAdmissionCatalog::new();
        catalog.register(
            OWNER,
            offer.reference.clone(),
            PostgresQueryEntityAdmission::new(
                "EXISTS (SELECT 1 FROM fixture_supplier_admission a
                  WHERE a.tenant_id = {{entity}}.tenant_id AND a.kind = 'offer'
                    AND a.entity_id = {{entity}}.entity_id
                    AND a.active AND a.revision = {{entity}}.source_version)",
            )?,
        )?;
        extensions.insert(catalog);
        Ok(
            materialize_postgres_index_query_runtime(&mut extensions, db.clone())?
                .expect("selected read runtime"),
        )
    }

    async fn verify_supersession(
        db: &DatabaseConnection,
        options: ConnectOptions,
        offer: &IndexSchema,
        profile: &IndexSchema,
        original: &IndexRecord,
        previous: (&dyn IndexQueryPort, String),
    ) -> TestResult {
        let (old_port, old_cursor) = previous;
        let registrations = PostgresSchemaRegistrationStore::new(db.clone());
        let store = PostgresMutationStore::new(db.clone());
        let mut newer = offer.clone();
        newer.reference.version = SchemaVersion::new(2);
        // Model a compatible additive release without changing the portable v1 fixture.
        let mut optional = newer.fields[0].clone();
        optional.name = FieldName::new("dispatch_window_minutes")?;
        optional.nullable = true;
        newer.fields.push(optional);
        let both_versions = register_schemas([offer.clone(), newer.clone(), profile.clone()]);
        let schemas = materialize_index_schema_registry(&both_versions)?.expect("both versions");
        let registry = schemas.registry();

        // Stage and materialize v2 without retiring or rewriting v1.
        registrations.register(TENANT, &newer).await?;
        let mut v2 = original.clone();
        v2.key.schema = newer.reference.clone();
        v2.source_version = 2;
        let current = upsert(v2.clone());
        store.apply(registry, &current).await?;
        let mut second = v2.clone();
        second.key.entity_id = SECOND;
        second
            .fields
            .insert(FieldName::new("dispatch_minutes")?, IndexValue::Integer(35));
        let current_second = upsert(second.clone());
        store.apply(registry, &current_second).await?;

        let before =
            dispatchable_offers(old_port, Some(TENANT), &offer.reference, 35, 1, None).await?;
        assert_eq!((before.offers, before.total), (vec![(SECOND, 35)], 1));

        // Two separate connections try promotion and an incompatible redeclaration.
        let peer = Database::connect(options.clone()).await?;
        let peer_registrations = PostgresSchemaRegistrationStore::new(peer.clone());
        let mut conflicting = newer.clone();
        conflicting.fields[0].filterable = false;
        let (promote, reject) = tokio::join!(
            registrations.register_current(TENANT, &newer),
            peer_registrations.register(TENANT, &conflicting),
        );
        assert_eq!(promote?.retired_schema_count(), 1);
        assert!(
            matches!(reject, Err(SchemaRegistrationError::VersionConflict { reference })
            if reference == newer.reference)
        );

        assert!(matches!(
            dispatchable_offers(old_port, Some(TENANT), &offer.reference, 35, 1, Some(old_cursor.clone())).await,
            Err(ReadError::Index(IndexQueryExecutionError::SchemaNotReady {
                reference, reason: PersistedSchemaReadinessFailure::Inactive,
            })) if reference == offer.reference
        ));
        assert!(
            matches!(registrations.register_current(TENANT, offer).await,
            Err(SchemaRegistrationError::NonMonotonicVersion { latest, attempted, .. })
                if latest == newer.reference.version && attempted == offer.reference.version)
        );

        // A pending v1 source refresh cannot use retirement to acknowledge or
        // change the active route. Its already delivered v1 receipt survives.
        let mut late = original.clone();
        late.source_version = 2;
        let late = upsert(late);
        assert!(matches!(
            store.persist_source_refresh_batch(
                registry, TENANT, offer, OWNER, vec![late.mutation().clone()],
            ).await,
            Err(SourceRefreshBatchError::Schema(SchemaRegistrationError::SchemaRetired(reference)))
                if reference == offer.reference
        ));
        assert!(!store.has_terminal_delivery(&late).await?);
        assert!(
            store
                .has_terminal_delivery(&upsert(original.clone()))
                .await?
        );

        set_admission(db, &v2, 2, true).await?;
        set_admission(db, &second, 2, true).await?;
        let v2_port = compose_version(&peer, &newer, profile)?;
        assert!(matches!(
            dispatchable_offers(
                &v2_port,
                Some(TENANT),
                &newer.reference,
                35,
                1,
                Some(old_cursor)
            )
            .await,
            Err(ReadError::Index(IndexQueryExecutionError::Build(
                PostgresQueryPageBuildError::Query(PostgresQueryBuildError::Cursor(
                    CursorValidationError::QueryFingerprintMismatch
                ))
            )))
        ));
        let first =
            dispatchable_offers(&v2_port, Some(TENANT), &newer.reference, 35, 1, None).await?;
        assert_eq!((first.offers, first.total), (vec![(OFFER, 25)], 2));
        let current_cursor = first.next.expect("second v2 offer");

        // Model host removal by omitting the selected binding in a fresh
        // composition. This is not a package-manager drain or trust decision.
        drop(v2_port);
        peer.close().await?;
        let restarted = Database::connect(options).await?;
        let mut omitted = ModuleRuntimeExtensions::default();
        assert!(materialize_index_source_registry(&omitted)?.is_none());
        assert!(
            materialize_postgres_index_query_runtime(&mut omitted, restarted.clone())?.is_none()
        );
        let retained = PostgresMutationStore::new(restarted.clone());
        assert!(retained.has_terminal_delivery(&current).await?);
        assert!(retained.has_terminal_delivery(&current_second).await?);
        let row = restarted.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT count(*) AS retained FROM index_entities
              WHERE tenant_id = $1 AND module_name = $2 AND entity_name = 'offer' AND schema_version = 1",
            [TENANT.into(), OWNER.into()],
        )).await?.expect("retained row count");
        assert_eq!(row.try_get::<i64>("", "retained")?, 3);

        let rebound = compose_version(&restarted, &newer, profile)?;
        assert!(matches!(
            dispatchable_offers(
                &rebound,
                None,
                &newer.reference,
                35,
                1,
                Some(current_cursor)
            )
            .await,
            Err(ReadError::Denied)
        ));
        let fresh =
            dispatchable_offers(&rebound, Some(TENANT), &newer.reference, 35, 50, None).await?;
        assert_eq!(
            (fresh.offers, fresh.total, fresh.next),
            (vec![(OFFER, 25), (SECOND, 35)], 2, None)
        );
        Ok(())
    }
}
