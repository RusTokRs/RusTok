#[path = "postgres_reference_equivalence_tests/hardening.rs"]
mod hardening;
#[path = "../../../tests/support/postgres.rs"]
mod postgres;
mod read_baseline;
mod reference_fixture;
mod scoped_one;
#[path = "postgres_reference_equivalence_tests/timed_transport.rs"]
mod timed_transport;

use std::{collections::BTreeMap, sync::Arc};

use reference_fixture::ReferenceFixture;
use rustok_core::MigrationSource;
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

use crate::{
    EntityKey, EntityName, FieldCardinality, FieldName, FieldPath, FilterExpr, IndexField,
    IndexLink, IndexLinkValue, IndexModule, IndexMutation, IndexQuery, IndexQueryPage,
    IndexQueryPort, IndexQueryScope, IndexRecord, IndexSchema, IndexValue, IndexValueType,
    LinkCardinality, LinkName, LinkedEntityKey, LocaleKey, LocaleMode, ModuleName,
    MutationDelivery, OrderDirection, OrderExpr, Pagination, PostgresIndexQueryPort,
    PostgresMutationStore, PostgresSchemaRegistrationStore, SchemaRef, SchemaRegistry,
    SchemaVersion,
};

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const TENANT: Uuid = Uuid::from_u128(0x11111111111111111111111111111111);
const LOCALE: &str = "en-US";
const TEST_POOL_MAX_CONNECTIONS: u32 = 4;

struct PostgresTestDb {
    control: DatabaseConnection,
    db: DatabaseConnection,
    schema_name: String,
}

impl PostgresTestDb {
    async fn setup() -> TestResult<Self> {
        let database_url = postgres::database_url()?;

        let control = connect(&database_url).await?;
        let schema_name = format!("rustok_index_equivalence_{}", Uuid::new_v4().simple());
        control
            .execute_unprepared(&format!(r#"CREATE SCHEMA "{schema_name}""#))
            .await?;

        let mut db_options = ConnectOptions::new(database_url);
        db_options
            .max_connections(TEST_POOL_MAX_CONNECTIONS)
            .min_connections(1)
            .sqlx_logging(false)
            .set_schema_search_path(schema_name.clone());
        let db = Database::connect(db_options).await?;
        db.execute_unprepared("CREATE TABLE tenants (id UUID NOT NULL PRIMARY KEY)")
            .await?;
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO tenants (id) VALUES ($1)",
            vec![TENANT.into()],
        ))
        .await?;

        let manager = SchemaManager::new(&db);
        for migration in IndexModule.migrations() {
            migration.up(&manager).await?;
        }

        Ok(Self {
            control,
            db,
            schema_name,
        })
    }

    async fn cleanup(self) -> TestResult<()> {
        self.control
            .execute_unprepared(&format!(
                r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#,
                self.schema_name
            ))
            .await?;
        Ok(())
    }
}

async fn connect(database_url: &str) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(database_url.to_owned());
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    Ok(Database::connect(options).await?)
}

struct Fixture {
    registry: Arc<SchemaRegistry>,
    records: Vec<IndexRecord>,
    schemas: Vec<IndexSchema>,
}

impl Fixture {
    fn new() -> Self {
        let channel = schema_ref("channel");
        let variant = schema_ref("variant");
        let product = schema_ref("product");

        let channel_schema = IndexSchema {
            reference: channel.clone(),
            locale_mode: LocaleMode::None,
            fields: vec![
                field(
                    "id",
                    IndexValueType::Uuid,
                    FieldCardinality::One,
                    false,
                    true,
                ),
                field(
                    "name",
                    IndexValueType::String,
                    FieldCardinality::One,
                    false,
                    true,
                ),
            ],
            links: Vec::new(),
        };
        let variant_schema = IndexSchema {
            reference: variant.clone(),
            locale_mode: LocaleMode::Required,
            fields: vec![
                field(
                    "id",
                    IndexValueType::Uuid,
                    FieldCardinality::One,
                    false,
                    true,
                ),
                field(
                    "score",
                    IndexValueType::Integer,
                    FieldCardinality::One,
                    false,
                    true,
                ),
                field(
                    "title",
                    IndexValueType::String,
                    FieldCardinality::One,
                    true,
                    true,
                ),
                field(
                    "tags",
                    IndexValueType::String,
                    FieldCardinality::Many,
                    false,
                    false,
                ),
            ],
            links: Vec::new(),
        };
        let product_schema = IndexSchema {
            reference: product.clone(),
            locale_mode: LocaleMode::Required,
            fields: vec![
                field(
                    "id",
                    IndexValueType::Uuid,
                    FieldCardinality::One,
                    false,
                    true,
                ),
                field(
                    "score",
                    IndexValueType::Integer,
                    FieldCardinality::One,
                    false,
                    true,
                ),
                field(
                    "title",
                    IndexValueType::String,
                    FieldCardinality::One,
                    true,
                    true,
                ),
                field(
                    "channel_id",
                    IndexValueType::Uuid,
                    FieldCardinality::One,
                    false,
                    false,
                ),
            ],
            links: vec![
                IndexLink {
                    name: link("channel"),
                    source_fields: vec![field_name("channel_id")],
                    target_schema: channel.clone(),
                    target_fields: vec![field_name("id")],
                    cardinality: LinkCardinality::One,
                },
                IndexLink {
                    name: link("variants"),
                    source_fields: vec![field_name("id")],
                    target_schema: variant.clone(),
                    target_fields: vec![field_name("id")],
                    cardinality: LinkCardinality::Many,
                },
            ],
        };

        let schemas = vec![
            product_schema.clone(),
            channel_schema.clone(),
            variant_schema.clone(),
        ];
        let mut registry = SchemaRegistry::new();
        registry
            .register_batch(schemas.clone())
            .expect("equivalence schemas should register");

        let c1 = Uuid::from_u128(1);
        let c2 = Uuid::from_u128(2);
        let v1 = Uuid::from_u128(11);
        let v2 = Uuid::from_u128(12);
        let v3 = Uuid::from_u128(13);
        let v4 = Uuid::from_u128(14);
        let p1 = Uuid::from_u128(101);
        let p2 = Uuid::from_u128(102);
        let p3 = Uuid::from_u128(103);
        let p4 = Uuid::from_u128(104);

        let product_schemas = ProductTestSchemas {
            product: &product,
            channel: &channel,
            variant: &variant,
        };
        let records = vec![
            channel_record(&channel, c1, "retail"),
            channel_record(&channel, c2, "wholesale"),
            variant_record(
                &variant,
                v1,
                7,
                IndexValue::String("blue".to_owned()),
                &["featured", "summer"],
            ),
            variant_record(&variant, v2, 3, IndexValue::Null, &["clearance"]),
            variant_record(
                &variant,
                v3,
                11,
                IndexValue::String("blocked".to_owned()),
                &["clearance"],
            ),
            variant_record(
                &variant,
                v4,
                9,
                IndexValue::String("green".to_owned()),
                &["featured"],
            ),
            product_record(
                product_schemas,
                p1,
                10,
                IndexValue::String("Alpha".to_owned()),
                c1,
                &[v1, v2],
            ),
            product_record(
                product_schemas,
                p2,
                20,
                IndexValue::String("Beta".to_owned()),
                c2,
                &[v3],
            ),
            product_record(product_schemas, p3, 15, IndexValue::Null, c1, &[v4]),
            product_record(
                product_schemas,
                p4,
                5,
                IndexValue::String("Delta".to_owned()),
                c2,
                &[],
            ),
        ];

        Self {
            registry: Arc::new(registry),
            records,
            schemas,
        }
    }

    // Synthetic Variant-to-Channel relation for generic graph tests, not a
    // declaration about where Product stores channel visibility.
    fn with_nested_channels() -> Self {
        let mut fixture = Self::new();
        let variant = schema_ref("variant");
        let channel = schema_ref("channel");
        fixture
            .schemas
            .iter_mut()
            .find(|schema| schema.reference == variant)
            .unwrap()
            .links
            .push(IndexLink {
                name: link("channels"),
                source_fields: vec![field_name("id")],
                target_schema: channel.clone(),
                target_fields: vec![field_name("id")],
                cardinality: LinkCardinality::Many,
            });
        let mut registry = SchemaRegistry::new();
        registry.register_batch(fixture.schemas.clone()).unwrap();
        fixture.registry = Arc::new(registry);

        for record in fixture
            .records
            .iter_mut()
            .filter(|record| record.key.schema == variant)
        {
            let targets: &[u128] = match record.key.entity_id.as_u128() {
                11 => &[2],
                12 | 14 => &[1],
                13 => &[1, 2],
                id => panic!("unexpected fixture Variant {id}"),
            };
            record.links.push(IndexLinkValue {
                name: link("channels"),
                targets: targets
                    .iter()
                    .map(|id| LinkedEntityKey {
                        schema: channel.clone(),
                        entity_id: Uuid::from_u128(*id),
                        locale: None,
                    })
                    .collect(),
            });
        }
        fixture
    }
}

fn schema_ref(entity: &str) -> SchemaRef {
    SchemaRef {
        module: ModuleName::new("catalog").unwrap(),
        entity: EntityName::new(entity).unwrap(),
        version: SchemaVersion::INITIAL,
    }
}

fn field(
    name: &str,
    value_type: IndexValueType,
    cardinality: FieldCardinality,
    nullable: bool,
    sortable: bool,
) -> IndexField {
    IndexField {
        name: field_name(name),
        value_type,
        cardinality,
        nullable,
        selectable: true,
        filterable: true,
        sortable,
    }
}

fn field_name(value: &str) -> FieldName {
    FieldName::new(value).unwrap()
}

fn link(value: &str) -> LinkName {
    LinkName::new(value).unwrap()
}

fn root_path(field: &str) -> FieldPath {
    FieldPath::new(field_name(field))
}

fn linked_path(links: &[&str], field: &str) -> FieldPath {
    FieldPath::linked(links.iter().map(|value| link(value)), field_name(field))
}

fn locale() -> LocaleKey {
    LocaleKey::new(LOCALE).unwrap()
}

fn channel_record(schema: &SchemaRef, entity_id: Uuid, name: &str) -> IndexRecord {
    IndexRecord {
        key: EntityKey {
            tenant_id: TENANT,
            schema: schema.clone(),
            entity_id,
            locale: None,
        },
        source_version: 1,
        fields: BTreeMap::from([
            (field_name("id"), IndexValue::Uuid(entity_id)),
            (field_name("name"), IndexValue::String(name.to_owned())),
        ]),
        links: Vec::new(),
    }
}

fn variant_record(
    schema: &SchemaRef,
    entity_id: Uuid,
    score: i64,
    title: IndexValue,
    tags: &[&str],
) -> IndexRecord {
    IndexRecord {
        key: EntityKey {
            tenant_id: TENANT,
            schema: schema.clone(),
            entity_id,
            locale: Some(locale()),
        },
        source_version: 1,
        fields: BTreeMap::from([
            (field_name("id"), IndexValue::Uuid(entity_id)),
            (field_name("score"), IndexValue::Integer(score)),
            (field_name("title"), title),
            (
                field_name("tags"),
                IndexValue::List(
                    tags.iter()
                        .map(|value| IndexValue::String((*value).to_owned()))
                        .collect(),
                ),
            ),
        ]),
        links: Vec::new(),
    }
}

#[derive(Clone, Copy)]
struct ProductTestSchemas<'a> {
    product: &'a SchemaRef,
    channel: &'a SchemaRef,
    variant: &'a SchemaRef,
}

fn product_record(
    schemas: ProductTestSchemas<'_>,
    entity_id: Uuid,
    score: i64,
    title: IndexValue,
    channel_id: Uuid,
    variant_ids: &[Uuid],
) -> IndexRecord {
    IndexRecord {
        key: EntityKey {
            tenant_id: TENANT,
            schema: schemas.product.clone(),
            entity_id,
            locale: Some(locale()),
        },
        source_version: 1,
        fields: BTreeMap::from([
            (field_name("id"), IndexValue::Uuid(entity_id)),
            (field_name("score"), IndexValue::Integer(score)),
            (field_name("title"), title),
            (field_name("channel_id"), IndexValue::Uuid(channel_id)),
        ]),
        links: vec![
            IndexLinkValue {
                name: link("channel"),
                targets: vec![LinkedEntityKey {
                    schema: schemas.channel.clone(),
                    entity_id: channel_id,
                    locale: None,
                }],
            },
            IndexLinkValue {
                name: link("variants"),
                targets: variant_ids
                    .iter()
                    .map(|entity_id| LinkedEntityKey {
                        schema: schemas.variant.clone(),
                        entity_id: *entity_id,
                        locale: Some(locale()),
                    })
                    .collect(),
            },
        ],
    }
}

fn query(
    fields: Vec<FieldPath>,
    filter: Option<FilterExpr>,
    order_by: Vec<OrderExpr>,
) -> IndexQuery {
    IndexQuery {
        scope: IndexQueryScope {
            tenant_id: TENANT,
            locale: Some(locale()),
        },
        schema: schema_ref("product"),
        fields,
        filter,
        order_by,
        pagination: Pagination::Cursor {
            first: 10,
            after: None,
        },
        include_exact_count: true,
    }
}

async fn assert_equivalent(
    port: &PostgresIndexQueryPort,
    reference: &ReferenceFixture<'_>,
    query: IndexQuery,
) -> TestResult<IndexQueryPage> {
    let expected = reference.page(&query);
    let actual = port.execute_query(query).await?;
    assert_eq!(actual, expected);
    Ok(actual)
}

#[test]
fn scoped_filter_rejects_unsupported_paths_and_order() {
    use crate::{AggregateOrderValidationError, QueryValidationError};
    let fixture = Fixture::with_nested_channels();
    let scoped = |name, predicate| FilterExpr::AnyLinked {
        link: link(name),
        predicate: Box::new(predicate),
    };
    let score = FilterExpr::Gte(linked_path(&["variants"], "score"), IndexValue::Integer(7));
    let mut candidate = query(vec![root_path("id")], None, Vec::new());
    candidate.filter = Some(scoped(
        "channel",
        FilterExpr::Eq(
            linked_path(&["channel"], "name"),
            IndexValue::String("retail".to_owned()),
        ),
    ));
    assert!(matches!(
        fixture.registry.validate_query(&candidate),
        Err(QueryValidationError::ScopedFilterRequiresManyLink(_))
    ));

    candidate.filter = Some(scoped(
        "variants",
        FilterExpr::And(vec![
            score.clone(),
            FilterExpr::Gt(root_path("score"), IndexValue::Integer(7)),
        ]),
    ));
    assert!(matches!(
        fixture.registry.validate_query(&candidate),
        Err(QueryValidationError::ScopedFilterPath { .. })
    ));

    candidate.filter = Some(scoped(
        "variants",
        FilterExpr::Not(Box::new(scoped("variants", score.clone()))),
    ));
    assert!(matches!(
        fixture.registry.validate_query(&candidate),
        Err(QueryValidationError::UnknownLink { schema, .. }) if schema == schema_ref("variant")
    ));

    candidate.filter = Some(scoped("variants", scoped("channels", score.clone())));
    assert!(matches!(
        fixture.registry.validate_query(&candidate),
        Err(QueryValidationError::ScopedFilterPath { .. })
    ));

    candidate.filter = Some(scoped(
        "variants",
        FilterExpr::Eq(
            linked_path(&["variants", "channels"], "name"),
            IndexValue::String("retail".to_owned()),
        ),
    ));
    assert!(matches!(
        fixture.registry.validate_query(&candidate),
        Err(QueryValidationError::ScopedFilterPath { .. })
    ));

    let mut folded = crate::LocalizedEntityQuery::new(candidate.clone(), None, None);
    assert!(matches!(
        fixture.registry.validate_localized_entity_query(&folded),
        Err(crate::LocalizedEntityQueryValidationError::Query(
            QueryValidationError::ScopedFilterPath { .. }
        ))
    ));
    folded.query.filter = Some(scoped(
        "variants",
        scoped(
            "channels",
            FilterExpr::Eq(
                linked_path(&["variants", "channels"], "name"),
                IndexValue::String("retail".to_owned()),
            ),
        ),
    ));
    assert!(
        fixture
            .registry
            .validate_localized_entity_query(&folded)
            .is_ok()
    );
    folded.query.filter = Some(score.clone());
    assert!(matches!(
        fixture.registry.validate_localized_entity_query(&folded),
        Err(crate::LocalizedEntityQueryValidationError::LinkedPathPending(_))
    ));
    candidate.filter = Some(scoped("variants", score.clone()));
    folded.query.filter = candidate.filter.clone();
    assert!(
        fixture
            .registry
            .validate_localized_entity_query(&folded)
            .is_ok()
    );
    let selected = folded.query.fields.clone();
    folded.query.fields.push(linked_path(&["channel"], "name"));
    assert!(matches!(
        fixture.registry.validate_localized_entity_query(&folded),
        Err(crate::LocalizedEntityQueryValidationError::LinkedPathPending(_))
    ));
    folded.query.fields = selected;
    folded.any_locale_filter = candidate.filter.clone();
    assert!(matches!(
        fixture.registry.validate_localized_entity_query(&folded),
        Err(crate::LocalizedEntityQueryValidationError::AnyLocaleLinkedPath(_))
    ));
    candidate.order_by.push(OrderExpr {
        field: linked_path(&["variants"], "score"),
        direction: OrderDirection::MinAsc,
    });
    candidate.pagination = Pagination::Offset {
        limit: 1,
        offset: 0,
    };
    assert!(
        fixture
            .registry
            .validate_query_with_aggregate_ordering(&candidate)
            .is_ok()
    );
    let scope = scoped("variants", score);
    for filter in [
        FilterExpr::Or(vec![
            scope.clone(),
            FilterExpr::Gt(root_path("score"), IndexValue::Integer(7)),
        ]),
        FilterExpr::Not(Box::new(scope.clone())),
        FilterExpr::And(vec![scope.clone(), scope]),
    ] {
        candidate.filter = Some(filter);
        assert!(matches!(
            fixture
                .registry
                .validate_query_with_aggregate_ordering(&candidate),
            Err(AggregateOrderValidationError::AmbiguousScopedAggregateOrdering(_))
        ));
    }
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_query_port_matches_reference_fixture() -> TestResult<()> {
    let test_db = PostgresTestDb::setup().await?;
    let fixture = Fixture::new();

    let registration = PostgresSchemaRegistrationStore::new(test_db.db.clone());
    for schema in &fixture.schemas {
        registration.register(TENANT, schema).await?;
    }

    let mutation_store = PostgresMutationStore::new(test_db.db.clone());
    for (index, record) in fixture.records.iter().cloned().enumerate() {
        let delivery = MutationDelivery::new(
            "m4-postgres-reference-equivalence",
            format!("record-{index}"),
            IndexMutation::Upsert {
                event_id: Uuid::from_u128(1000 + index as u128),
                record,
            },
        )?;
        mutation_store.apply(&fixture.registry, &delivery).await?;
    }

    let port = PostgresIndexQueryPort::new(test_db.db.clone(), Arc::clone(&fixture.registry));
    let reference = ReferenceFixture::new(&fixture.registry, &fixture.records);

    let mut first_page_query = query(
        vec![
            root_path("id"),
            root_path("score"),
            linked_path(&["channel"], "name"),
        ],
        Some(FilterExpr::And(vec![
            FilterExpr::Gte(root_path("score"), IndexValue::Integer(10)),
            FilterExpr::IsNull(root_path("title"), false),
        ])),
        vec![OrderExpr {
            field: root_path("score"),
            direction: OrderDirection::Desc,
        }],
    );
    first_page_query.pagination = Pagination::Cursor {
        first: 1,
        after: None,
    };
    let first_page = assert_equivalent(&port, &reference, first_page_query.clone()).await?;
    let mut second_page_query = first_page_query;
    second_page_query.pagination = Pagination::Cursor {
        first: 1,
        after: first_page.next_cursor,
    };
    assert_equivalent(&port, &reference, second_page_query).await?;

    assert_equivalent(
        &port,
        &reference,
        query(
            vec![root_path("id"), linked_path(&["channel"], "name")],
            Some(FilterExpr::Eq(
                linked_path(&["channel"], "name"),
                IndexValue::String("retail".to_owned()),
            )),
            Vec::new(),
        ),
    )
    .await?;

    assert_equivalent(
        &port,
        &reference,
        query(
            vec![
                root_path("id"),
                linked_path(&["variants"], "id"),
                linked_path(&["variants"], "score"),
                linked_path(&["variants"], "tags"),
            ],
            Some(FilterExpr::And(vec![
                FilterExpr::Gte(linked_path(&["variants"], "score"), IndexValue::Integer(7)),
                FilterExpr::Contains(
                    linked_path(&["variants"], "tags"),
                    IndexValue::String("featured".to_owned()),
                ),
                FilterExpr::Ne(
                    linked_path(&["variants"], "title"),
                    IndexValue::String("blocked".to_owned()),
                ),
            ])),
            Vec::new(),
        ),
    )
    .await?;

    assert_equivalent(
        &port,
        &reference,
        query(
            vec![root_path("id")],
            Some(FilterExpr::IsNull(
                linked_path(&["variants"], "title"),
                true,
            )),
            Vec::new(),
        ),
    )
    .await?;

    let same_variant = |predicate| FilterExpr::AnyLinked {
        link: link("variants"),
        predicate: Box::new(predicate),
    };
    let score_at_least_seven =
        FilterExpr::Gte(linked_path(&["variants"], "score"), IndexValue::Integer(7));
    let tagged = |tag: &str| {
        FilterExpr::Contains(
            linked_path(&["variants"], "tags"),
            IndexValue::String(tag.to_owned()),
        )
    };
    let split = FilterExpr::And(vec![score_at_least_seven.clone(), tagged("clearance")]);
    let ids = |page: &IndexQueryPage| {
        page.items
            .iter()
            .map(|item| item.entity_id)
            .collect::<Vec<_>>()
    };
    let mut scoped_query = query(vec![root_path("id")], Some(split.clone()), Vec::new());
    let independent = assert_equivalent(&port, &reference, scoped_query.clone()).await?;
    assert_eq!(
        ids(&independent),
        [Uuid::from_u128(101), Uuid::from_u128(102)]
    );
    assert_eq!(independent.exact_count, Some(2));

    scoped_query.filter = Some(same_variant(split));
    let scoped = assert_equivalent(&port, &reference, scoped_query.clone()).await?;
    assert_eq!(ids(&scoped), [Uuid::from_u128(102)]);
    assert_eq!(scoped.exact_count, Some(1));

    // A negated existence includes a Product with no children. A null on one
    // child is not disqualified by a non-null title on a different child.
    let has_null_title = same_variant(FilterExpr::IsNull(
        linked_path(&["variants"], "title"),
        true,
    ));
    scoped_query.filter = Some(has_null_title.clone());
    let scoped_null = assert_equivalent(&port, &reference, scoped_query.clone()).await?;
    assert_eq!(ids(&scoped_null), [Uuid::from_u128(101)]);
    scoped_query.filter = Some(FilterExpr::Not(Box::new(has_null_title)));
    let negated = assert_equivalent(&port, &reference, scoped_query.clone()).await?;
    assert_eq!(
        ids(&negated),
        [
            Uuid::from_u128(102),
            Uuid::from_u128(103),
            Uuid::from_u128(104)
        ]
    );
    assert_eq!(negated.exact_count, Some(3));

    let featured = FilterExpr::And(vec![score_at_least_seven, tagged("featured")]);
    scoped_query.fields.push(linked_path(&["variants"], "id"));
    scoped_query.filter = Some(same_variant(featured.clone()));
    scoped_query.pagination = Pagination::Cursor {
        first: 1,
        after: None,
    };
    let scoped_first = assert_equivalent(&port, &reference, scoped_query.clone()).await?;
    assert_eq!(ids(&scoped_first), [Uuid::from_u128(101)]);
    assert_eq!(scoped_first.exact_count, Some(2));
    // The filter selects Products, not which children to project.
    assert_eq!(scoped_first.items[0].nested_relations[0].items.len(), 2);
    let after = scoped_first
        .next_cursor
        .expect("expected the second scoped result");
    scoped_query.pagination = Pagination::Cursor {
        first: 1,
        after: Some(after.clone()),
    };
    let scoped_second = assert_equivalent(&port, &reference, scoped_query.clone()).await?;
    assert_eq!(ids(&scoped_second), [Uuid::from_u128(103)]);
    assert_eq!(scoped_second.exact_count, Some(2));
    assert!(!scoped_second.has_more);
    scoped_query.filter = Some(featured);
    assert!(matches!(
        crate::CursorCodec::decode_scoped_for_query(&after, &scoped_query, &fixture.registry,),
        Err(crate::CursorValidationError::QueryFingerprintMismatch)
    ));

    let mut offset_query = query(
        vec![root_path("id"), root_path("score")],
        None,
        vec![OrderExpr {
            field: root_path("score"),
            direction: OrderDirection::Asc,
        }],
    );
    offset_query.pagination = Pagination::Offset {
        limit: 2,
        offset: 1,
    };
    assert_equivalent(&port, &reference, offset_query).await?;

    // Price-like fixture: Product 101 has an unmatched value of 3 and a
    // matched value of 12. Product 103 has a matched value of 9. An aggregate
    // over all children would put Product 101 first, which is incorrect.
    let mut repriced = fixture.records.clone();
    let variant = repriced
        .iter_mut()
        .find(|row| {
            row.key.schema == schema_ref("variant") && row.key.entity_id == Uuid::from_u128(11)
        })
        .expect("fixture Variant 11");
    variant
        .fields
        .insert(field_name("score"), IndexValue::Integer(12));
    variant.source_version += 1;
    let delivery = MutationDelivery::from_event(
        "m8-scoped-aggregate-equivalence",
        IndexMutation::Upsert {
            event_id: Uuid::new_v4(),
            record: variant.clone(),
        },
    )?;
    mutation_store.apply(&fixture.registry, &delivery).await?;
    let repriced_reference = ReferenceFixture::new(&fixture.registry, &repriced);
    for (tag, direction, expected) in [
        ("featured", OrderDirection::MinAsc, [103, 101]),
        ("clearance", OrderDirection::MaxDesc, [102, 101]),
    ] {
        let mut ordered = query(
            vec![root_path("id")],
            Some(FilterExpr::And(vec![
                FilterExpr::Gt(root_path("score"), IndexValue::Integer(0)),
                same_variant(tagged(tag)),
            ])),
            vec![OrderExpr {
                field: linked_path(&["variants"], "score"),
                direction,
            }],
        );
        for (offset, id) in expected.into_iter().enumerate() {
            ordered.pagination = Pagination::Offset {
                limit: 1,
                offset: offset as u64,
            };
            let page = assert_equivalent(&port, &repriced_reference, ordered.clone()).await?;
            assert_eq!(ids(&page), [Uuid::from_u128(id)]);
            assert_eq!(page.exact_count, Some(2));
            assert_eq!(page.has_more, offset == 0);
        }
    }

    test_db.cleanup().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_nested_scopes_keep_the_same_child_chain() -> TestResult<()> {
    let test_db = PostgresTestDb::setup().await?;
    let mut fixture = Fixture::with_nested_channels();
    let variant = fixture
        .records
        .iter_mut()
        .find(|row| row.key.entity_id == Uuid::from_u128(11))
        .unwrap();
    variant
        .fields
        .insert(field_name("score"), IndexValue::Integer(12));
    let registration = PostgresSchemaRegistrationStore::new(test_db.db.clone());
    for schema in &fixture.schemas {
        registration.register(TENANT, schema).await?;
    }
    let mutation_store = PostgresMutationStore::new(test_db.db.clone());
    for record in &fixture.records {
        let delivery = MutationDelivery::from_event(
            "m8-nested-scope-equivalence",
            IndexMutation::Upsert {
                event_id: Uuid::new_v4(),
                record: record.clone(),
            },
        )?;
        mutation_store.apply(&fixture.registry, &delivery).await?;
    }
    let port = PostgresIndexQueryPort::new(test_db.db.clone(), Arc::clone(&fixture.registry));
    let reference = ReferenceFixture::new(&fixture.registry, &fixture.records);
    let scope = |name, predicate| FilterExpr::AnyLinked {
        link: link(name),
        predicate: Box::new(predicate),
    };
    let retail = FilterExpr::Eq(
        linked_path(&["variants", "channels"], "name"),
        IndexValue::String("retail".to_owned()),
    );
    let score = FilterExpr::Gte(linked_path(&["variants"], "score"), IndexValue::Integer(7));
    let request = |filter| query(vec![root_path("id")], Some(filter), Vec::new());
    let ids = |page: &IndexQueryPage| {
        page.items
            .iter()
            .map(|item| item.entity_id.as_u128())
            .collect::<Vec<_>>()
    };

    let eligible = scope(
        "variants",
        FilterExpr::And(vec![score.clone(), scope("channels", retail.clone())]),
    );
    let mut page_query = request(eligible);
    page_query.pagination = Pagination::Cursor {
        first: 1,
        after: None,
    };
    let first = assert_equivalent(&port, &reference, page_query.clone()).await?;
    // Product 101 has a high score and a retail channel on different variants.
    assert_eq!(ids(&first), [102]);
    assert_eq!(first.exact_count, Some(2));
    page_query.pagination = Pagination::Cursor {
        first: 1,
        after: Some(first.next_cursor.expect("second match")),
    };
    let second = assert_equivalent(&port, &reference, page_query).await?;
    assert_eq!(ids(&second), [103]);
    assert_eq!(second.exact_count, Some(2));
    assert!(!second.has_more);

    // Variant 13 has both retail and channel 2, but not on the same row.
    let wrong_channel = scope(
        "variants",
        scope(
            "channels",
            FilterExpr::And(vec![
                retail.clone(),
                FilterExpr::Eq(
                    linked_path(&["variants", "channels"], "id"),
                    IndexValue::Uuid(Uuid::from_u128(2)),
                ),
            ]),
        ),
    );
    let empty = assert_equivalent(&port, &reference, request(wrong_channel)).await?;
    assert_eq!(empty.exact_count, Some(0));
    assert!(empty.items.is_empty());

    let not_retail = scope(
        "variants",
        FilterExpr::And(vec![
            score,
            FilterExpr::Not(Box::new(scope("channels", retail.clone()))),
        ]),
    );
    let negated = assert_equivalent(&port, &reference, request(not_retail)).await?;
    assert_eq!(ids(&negated), [101]);
    assert_eq!(negated.exact_count, Some(1));

    let retail_variant = scope("variants", scope("channels", retail));
    let mut ordered = request(retail_variant);
    ordered.order_by.push(OrderExpr {
        field: linked_path(&["variants"], "score"),
        direction: OrderDirection::MaxDesc,
    });
    ordered.pagination = Pagination::Offset {
        limit: 10,
        offset: 0,
    };
    let page = assert_equivalent(&port, &reference, ordered.clone()).await?;
    // Variant 11's unmatched score of 12 must not outrank 11 and 9.
    assert_eq!(ids(&page), [102, 103, 101]);
    assert_eq!(page.exact_count, Some(3));

    let retail_channel = fixture
        .records
        .iter()
        .find(|row| row.key.entity_id == Uuid::from_u128(1))
        .unwrap();
    let delivery = MutationDelivery::from_event(
        "m8-nested-scope-equivalence",
        IndexMutation::Delete {
            event_id: Uuid::new_v4(),
            key: retail_channel.key.clone(),
            source_version: 2,
        },
    )?;
    mutation_store.apply(&fixture.registry, &delivery).await?;
    let remaining = fixture
        .records
        .iter()
        .filter(|row| row.key != retail_channel.key)
        .cloned()
        .collect::<Vec<_>>();
    let reference = ReferenceFixture::new(&fixture.registry, &remaining);
    let hidden = assert_equivalent(&port, &reference, ordered).await?;
    assert_eq!(hidden.exact_count, Some(0));
    assert!(hidden.items.is_empty());

    test_db.cleanup().await?;
    Ok(())
}
