use std::{
    str::FromStr,
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use sea_orm::{TransactionTrait, sqlx};
use serde_json::{Value, json};

use super::*;
use crate::{
    IndexQueryExecutionError, LocalizedEntityQuery, PersistedSchemaReadinessFailure,
    PostgresIndexQueryAdmissionCatalog, PostgresQueryEntityAdmission,
    PostgresSecondaryIndexManager, SecondaryIndexClaimOutcome, SecondaryIndexError,
    SecondaryIndexOperation, SecondaryIndexPlan, SecondaryIndexRequest,
};

async fn save(
    db: &DatabaseConnection,
    registry: &SchemaRegistry,
    record: IndexRecord,
) -> TestResult<()> {
    let delivery = MutationDelivery::from_event(
        "query-hardening",
        IndexMutation::Upsert {
            event_id: Uuid::new_v4(),
            record,
        },
    )?;
    PostgresMutationStore::new(db.clone())
        .apply(registry, &delivery)
        .await?;
    Ok(())
}

fn timestamp(value: &str) -> IndexValue {
    IndexValue::Timestamp(DateTime::<Utc>::from_str(value).unwrap())
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_query_timeouts_preserve_a_stricter_session_limit() -> TestResult<()> {
    let test_db = PostgresTestDb::setup().await?;
    let outcome = async {
        let fixture = Fixture::new();
        let registration = PostgresSchemaRegistrationStore::new(test_db.db.clone());
        for schema in &fixture.schemas {
            registration.register(TENANT, schema).await?;
        }

        let mut options = ConnectOptions::new(postgres::database_url()?);
        options
            .max_connections(1)
            .min_connections(1)
            .sqlx_logging(false)
            .set_schema_search_path(test_db.schema_name.clone());
        let reader = Database::connect(options).await?;
        reader
            .execute_unprepared("SET statement_timeout = '100ms'")
            .await?;
        let port = PostgresIndexQueryPort::new(reader.clone(), fixture.registry);
        let ordinary = query(vec![root_path("id")], None, Vec::new());
        let localized = LocalizedEntityQuery::new(ordinary.clone(), None, None);

        // The lock remains held even if a client returns early. Require a typed SQL
        // cancellation before the much longer request deadline, not an outer timeout.
        let lock = test_db.db.begin().await?;
        lock.execute_unprepared("LOCK TABLE index_schemas IN ACCESS EXCLUSIVE MODE")
            .await?;
        let readiness = tokio::time::timeout(
            Duration::from_secs(1),
            port.execute_localized_query_before(
                localized.clone(),
                Instant::now() + Duration::from_secs(5),
            ),
        )
        .await;
        lock.rollback().await?;
        assert!(matches!(
            readiness?,
            Err(IndexQueryExecutionError::BudgetExceeded {
                stage: "load persisted schema readiness"
            })
        ));

        let lock = test_db.db.begin().await?;
        lock.execute_unprepared("LOCK TABLE index_entities IN ACCESS EXCLUSIVE MODE")
            .await?;
        let page =
            tokio::time::timeout(Duration::from_secs(1), port.execute_query(ordinary.clone()))
                .await;
        lock.rollback().await?;
        assert!(matches!(
            page?,
            Err(IndexQueryExecutionError::BudgetExceeded { stage: "page" })
        ));

        assert_eq!(port.execute_query(ordinary).await?.exact_count, Some(0));
        let recovered = port
            .execute_localized_query_before(localized, Instant::now() + Duration::from_secs(5))
            .await?;
        assert_eq!(recovered.exact_count, Some(0));
        let setting: String = reader
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SHOW statement_timeout",
            ))
            .await?
            .ok_or("missing statement_timeout")?
            .try_get("", "statement_timeout")?;
        assert_eq!(setting, "100ms");
        reader.close().await?;
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;
    let cleanup = test_db.cleanup().await;
    outcome?;
    cleanup
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_localized_query_deadline_includes_pool_acquisition() -> TestResult<()> {
    let test_db = PostgresTestDb::setup().await?;
    let outcome = async {
        let fixture = Fixture::new();
        let localized =
            LocalizedEntityQuery::new(query(vec![root_path("id")], None, Vec::new()), None, None);
        let mut options = ConnectOptions::new(postgres::database_url()?);
        options
            .max_connections(1)
            .min_connections(1)
            .sqlx_logging(false)
            .set_schema_search_path(test_db.schema_name.clone());
        let reader = Database::connect(options).await?;
        let schema = &fixture
            .registry
            .get(&localized.query.schema)
            .unwrap()
            .schema;
        PostgresSchemaRegistrationStore::new(reader.clone())
            .register(TENANT, schema)
            .await?;
        let port = PostgresIndexQueryPort::new(reader.clone(), fixture.registry);
        let mut invalid = localized.clone();
        invalid.query.fields = vec![root_path("unknown_field")];
        assert!(matches!(
            port.execute_localized_query(invalid.clone()).await,
            Err(IndexQueryExecutionError::Plan(_))
        ));
        for expired in [invalid, localized.clone()] {
            let result = port
                .execute_localized_query_before(expired, Instant::now())
                .await;
            assert!(
                matches!(
                    result,
                    Err(IndexQueryExecutionError::BudgetExceeded {
                        stage: "prepare localized query"
                    })
                ),
                "{result:?}"
            );
        }
        let held = reader.begin().await?;
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            port.execute_localized_query_before(
                localized.clone(),
                Instant::now() + Duration::from_millis(250),
            ),
        )
        .await;
        held.rollback().await?;
        assert!(matches!(
            result?,
            Err(IndexQueryExecutionError::BudgetExceeded {
                stage: "begin localized query snapshot"
            })
        ));

        let page = port
            .execute_localized_query_before(localized, Instant::now() + Duration::from_secs(2))
            .await?;
        assert_eq!(page.exact_count, Some(0));
        reader.close().await?;
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;
    let cleanup = test_db.cleanup().await;
    outcome?;
    cleanup
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_localized_cursor_excludes_stale_rows_before_fold_and_count() -> TestResult<()> {
    let test = PostgresTestDb::setup().await?;
    let outcome = async {
        let schema = IndexSchema {
            reference: schema_ref("product"),
            locale_mode: LocaleMode::Required,
            fields: vec![
                field(
                    "title",
                    IndexValueType::String,
                    FieldCardinality::One,
                    true,
                    true,
                ),
                field(
                    "published_at",
                    IndexValueType::Timestamp,
                    FieldCardinality::One,
                    false,
                    true,
                ),
            ],
            links: Vec::new(),
        };
        let mut registry = SchemaRegistry::new();
        registry.register_batch(vec![schema.clone()])?;
        PostgresSchemaRegistrationStore::new(test.db.clone())
            .register(TENANT, &schema)
            .await?;
        let published_at = timestamp("2026-12-01T00:00:00Z");
        let old_timestamp = timestamp("2026-11-01T00:00:00Z");
        let row = |id, locale, revision, title: &str| -> TestResult<IndexRecord> {
            Ok(IndexRecord {
                key: EntityKey {
                    tenant_id: TENANT,
                    schema: schema.reference.clone(),
                    entity_id: Uuid::from_u128(id),
                    locale: Some(LocaleKey::new(locale)?),
                },
                source_version: revision,
                fields: BTreeMap::from([
                    (field_name("title"), IndexValue::String(title.to_owned())),
                    (
                        field_name("published_at"),
                        if revision == 1 {
                            old_timestamp.clone()
                        } else {
                            published_at.clone()
                        },
                    ),
                ]),
                links: Vec::new(),
            })
        };
        for (id, locale, revision, title) in [
            (101, "de", 1, "stale earlier anchor"),
            (101, LOCALE, 1, "stale requested title"),
            (101, "fr", 2, "needle in fallback"),
            (102, LOCALE, 2, "needle in requested locale"),
            (102, "it", 2, "duplicate needle match"),
            (103, LOCALE, 2, "otherwise eligible"),
            (103, "it", 1, "needle only in a stale locale"),
            (104, "fr", 1, "stale fallback title"),
            (104, "it", 2, "needle in a third locale"),
        ] {
            save(&test.db, &registry, row(id, locale, revision, title)?).await?;
        }
        let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
        admissions.register(
            "catalog",
            schema.reference.clone(),
            PostgresQueryEntityAdmission::new("{{entity}}.source_version >= 2")?,
        )?;
        let port = PostgresIndexQueryPort::with_admissions(
            test.db.clone(),
            Arc::new(registry),
            admissions,
        );
        let title = root_path("title");
        let published = root_path("published_at");
        let mut base = query(
            vec![title.clone()],
            Some(FilterExpr::Gte(published.clone(), published_at.clone())),
            vec![OrderExpr {
                field: published,
                direction: OrderDirection::Asc,
            }],
        );
        base.pagination = Pagination::Cursor {
            first: 1,
            after: None,
        };
        let localized = LocalizedEntityQuery::new(
            base,
            Some(LocaleKey::new("fr")?),
            Some(FilterExpr::TextLike(title.clone(), "%needle%".to_owned())),
        )
        .with_localized_projection_fields([title]);
        let expected = [
            (101, IndexValue::String("needle in fallback".to_owned())),
            (
                102,
                IndexValue::String("needle in requested locale".to_owned()),
            ),
            (104, IndexValue::Null),
        ];

        for direction in [OrderDirection::Asc, OrderDirection::Desc] {
            let mut query = localized.clone().with_identity_order_direction(direction);
            query.query.order_by[0].direction = direction;
            let mut expected = expected.clone();
            if direction == OrderDirection::Desc {
                expected.reverse();
            }
            for (index, (id, title)) in expected.into_iter().enumerate() {
                let page = port.execute_localized_query(query.clone()).await?;
                assert_eq!(page.exact_count, Some(3));
                assert_eq!(page.items.len(), 1);
                assert_eq!(page.items[0].entity_id, Uuid::from_u128(id));
                assert_eq!(page.items[0].fields[0].value, title);
                let has_more = index < 2;
                assert_eq!(page.has_more, has_more);
                assert_eq!(page.next_cursor.is_some(), has_more);
                query.query.pagination = Pagination::Cursor {
                    first: 1,
                    after: page.next_cursor,
                };
            }
        }

        // Reading the anchor rather than an explicit localized projection
        // preserves the match set and exposes the admitted anchor's title.
        let mut anchor_only = localized.clone();
        anchor_only.localized_projection_fields.clear();
        anchor_only.query.pagination = Pagination::Cursor {
            first: 10,
            after: None,
        };
        let page = port.execute_localized_query(anchor_only).await?;
        assert_eq!(page.exact_count, Some(3));
        assert_eq!(
            page.items
                .iter()
                .map(|item| item.entity_id.as_u128())
                .collect::<Vec<_>>(),
            [101, 102, 104],
        );
        assert_eq!(
            page.items[2].fields[0].value,
            IndexValue::String("needle in a third locale".to_owned())
        );
        save(
            &test.db,
            port.registry(),
            row(101, LOCALE, 2, "refreshed requested title")?,
        )
        .await?;
        let refreshed = port.execute_localized_query(localized).await?;
        assert_eq!(refreshed.exact_count, Some(3));
        assert_eq!(refreshed.items[0].entity_id, Uuid::from_u128(101));
        assert_eq!(
            refreshed.items[0].fields[0].value,
            IndexValue::String("refreshed requested title".to_owned())
        );
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;
    let cleanup = test.cleanup().await;
    outcome?;
    cleanup
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_nested_aggregate_counts_only_the_bound_chain() -> TestResult<()> {
    let test = PostgresTestDb::setup().await?;
    let mut fixture = Fixture::with_nested_channels();
    let channel = schema_ref("channel");
    fixture.records.retain(|row| row.key.schema != channel);
    for (id, name) in [
        (1, "retail-10"),
        (2, "wholesale-90"),
        (3, "retail-30"),
        (4, "retail-80"),
    ] {
        fixture
            .records
            .push(channel_record(&channel, Uuid::from_u128(id), name));
    }
    let variant = schema_ref("variant");
    for record in fixture
        .records
        .iter_mut()
        .filter(|row| row.key.schema == variant)
    {
        let ids: &[u128] = match record.key.entity_id.as_u128() {
            11 => &[1],
            12 | 14 => &[4],
            13 => &[1, 2, 3],
            id => panic!("unexpected Variant {id}"),
        };
        record.links[0].targets = ids
            .iter()
            .map(|id| LinkedEntityKey {
                schema: channel.clone(),
                entity_id: Uuid::from_u128(*id),
                locale: None,
            })
            .collect();
    }
    let registration = PostgresSchemaRegistrationStore::new(test.db.clone());
    for schema in &fixture.schemas {
        registration.register(TENANT, schema).await?;
    }
    for record in &fixture.records {
        save(&test.db, &fixture.registry, record.clone()).await?;
    }
    let port = PostgresIndexQueryPort::new(test.db.clone(), Arc::clone(&fixture.registry));
    let reference = ReferenceFixture::new(&fixture.registry, &fixture.records);
    let scope = |name, predicate| FilterExpr::AnyLinked {
        link: link(name),
        predicate: Box::new(predicate),
    };
    let score = FilterExpr::Gte(linked_path(&["variants"], "score"), IndexValue::Integer(7));
    let name = linked_path(&["variants", "channels"], "name");
    let retail = scope(
        "channels",
        FilterExpr::TextLike(name.clone(), "retail-%".to_owned()),
    );
    let mut request = query(
        vec![root_path("id")],
        None,
        vec![OrderExpr {
            field: name,
            direction: OrderDirection::MaxDesc,
        }],
    );
    for missing_or_ambiguous in [
        score.clone(),
        FilterExpr::And(vec![
            score.clone(),
            FilterExpr::Not(Box::new(retail.clone())),
        ]),
        FilterExpr::Or(vec![score.clone(), retail.clone()]),
        FilterExpr::And(vec![score.clone(), retail.clone(), retail.clone()]),
    ] {
        request.filter = Some(scope("variants", missing_or_ambiguous));
        assert!(matches!(
            fixture
                .registry
                .validate_query_with_aggregate_ordering(&request),
            Err(crate::AggregateOrderValidationError::AmbiguousScopedAggregateOrdering(_))
        ));
    }

    request.filter = Some(scope("variants", FilterExpr::And(vec![score, retail])));
    // Product 101 has 'retail-80' on its low-scoring Variant. Product 102 has
    // 'wholesale-90' on a qualifying Variant. Neither can supply MAX.
    for (direction, expected) in [
        (OrderDirection::MaxDesc, [103, 102, 101]),
        (OrderDirection::MinAsc, [101, 102, 103]),
    ] {
        request.order_by[0].direction = direction;
        let mut after = None;
        for id in expected {
            request.pagination = Pagination::Cursor { first: 1, after };
            let page = assert_equivalent(&port, &reference, request.clone()).await?;
            assert_eq!(page.exact_count, Some(3));
            assert_eq!(page.items.len(), 1);
            assert_eq!(page.items[0].entity_id, Uuid::from_u128(id));
            after = page.next_cursor;
        }
        assert!(after.is_none());
    }
    test.cleanup().await
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_localized_nested_scope_respects_anchor_and_target_admission() -> TestResult<()> {
    let test = PostgresTestDb::setup().await?;
    let fixture = Fixture::with_nested_channels();
    let channel = schema_ref("channel");
    let variant = schema_ref("variant");
    let row = |id| {
        fixture
            .records
            .iter()
            .find(|record| record.key.entity_id == Uuid::from_u128(id))
            .unwrap()
            .clone()
    };
    let registration = PostgresSchemaRegistrationStore::new(test.db.clone());
    for schema in &fixture.schemas {
        registration.register(TENANT, schema).await?;
    }
    for mut record in fixture.records.iter().cloned() {
        if record.key.entity_id == Uuid::from_u128(103) {
            // This unrelated root link stays stale but is not traversed by the query.
            let wholesale = Uuid::from_u128(2);
            record
                .fields
                .insert(field_name("channel_id"), IndexValue::Uuid(wholesale));
            record
                .links
                .iter_mut()
                .find(|entry| entry.name == link("channel"))
                .unwrap()
                .targets[0]
                .entity_id = wholesale;
        }
        save(&test.db, &fixture.registry, record).await?;
    }
    let translated = |id, locale: &str, title: &str| {
        let mut record = row(id);
        record.key.locale = Some(LocaleKey::new(locale).unwrap());
        record
            .fields
            .insert(field_name("title"), IndexValue::String(title.to_owned()));
        record.links.clear();
        record
    };
    let mut french_variant = translated(11, "fr", "French variant");
    french_variant.links.push(IndexLinkValue {
        name: link("channels"),
        targets: vec![LinkedEntityKey {
            schema: channel.clone(),
            entity_id: Uuid::from_u128(1),
            locale: None,
        }],
    });
    let mut french_product = translated(101, "fr", "needle in French");
    french_product.links.push(IndexLinkValue {
        name: link("variants"),
        targets: vec![LinkedEntityKey {
            schema: variant,
            entity_id: french_variant.key.entity_id,
            locale: french_variant.key.locale.clone(),
        }],
    });
    for record in [
        french_variant,
        french_product,
        translated(102, "fr", "French display"),
        translated(102, "it", "needle in Italian"),
        translated(103, "es", "Spanish fallback"),
        translated(103, "it", "needle on a second product"),
    ] {
        save(&test.db, &fixture.registry, record).await?;
    }

    let scope = |name, predicate| FilterExpr::AnyLinked {
        link: link(name),
        predicate: Box::new(predicate),
    };
    let retail = linked_path(&["variants", "channels"], "name");
    let title = root_path("title");
    let mut base = query(
        vec![title.clone()],
        Some(scope(
            "variants",
            FilterExpr::And(vec![
                FilterExpr::Gte(linked_path(&["variants"], "score"), IndexValue::Integer(7)),
                scope(
                    "channels",
                    FilterExpr::Eq(retail.clone(), IndexValue::String("retail".to_owned())),
                ),
            ]),
        )),
        vec![],
    );
    base.scope.locale = Some(LocaleKey::new("fr")?);
    base.pagination = Pagination::Cursor {
        first: 1,
        after: None,
    };
    let mut request = LocalizedEntityQuery::new(
        base,
        Some(LocaleKey::new("es")?),
        Some(FilterExpr::TextLike(title.clone(), "%needle%".to_owned())),
    )
    .with_localized_projection_fields([title]);

    let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
    admissions.register(
        "catalog",
        channel.clone(),
        PostgresQueryEntityAdmission::new("{{entity}}.source_version >= 2")?,
    )?;
    let port = PostgresIndexQueryPort::with_admissions(
        test.db.clone(),
        Arc::clone(&fixture.registry),
        admissions.clone(),
    );
    // The target owner's predicate applies even to the second-hop alias.
    let hidden = port.execute_localized_query(request.clone()).await?;
    assert_eq!(hidden.exact_count, Some(0));
    assert!(hidden.items.is_empty());

    let mut current = row(1);
    current.source_version = 2;
    save(&test.db, &fixture.registry, current).await?;
    let mut after = None;
    for (id, display) in [(102, "French display"), (103, "Spanish fallback")] {
        request.query.pagination = Pagination::Cursor { first: 1, after };
        let page = port.execute_localized_query(request.clone()).await?;
        // French links cannot rescue Product 101's split match on its English anchor.
        assert_eq!(page.exact_count, Some(2));
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].entity_id, Uuid::from_u128(id));
        assert_eq!(
            page.items[0].fields[0].value,
            IndexValue::String(display.to_owned())
        );
        after = page.next_cursor;
    }
    assert!(after.is_none());

    // Product 102 still has a current matching retail channel. The stale
    // wholesale sibling is on the queried chain, so freshness excludes it.
    admissions.require_current_link_targets("catalog", schema_ref("product"))?;
    let governed = PostgresIndexQueryPort::with_admissions(
        test.db.clone(),
        Arc::clone(&fixture.registry),
        admissions,
    );
    request.query.pagination = Pagination::Cursor {
        first: 1,
        after: None,
    };
    let pending = governed.execute_localized_query(request.clone()).await?;
    assert_eq!(pending.exact_count, Some(1));
    assert_eq!(pending.items.len(), 1);
    assert_eq!(pending.items[0].entity_id, Uuid::from_u128(103));
    assert!(!pending.has_more);
    let mut ordinary = request.query.clone();
    ordinary.scope.locale = Some(locale());
    let pending = governed.execute_query(ordinary).await?;
    assert_eq!(pending.exact_count, Some(1));
    assert_eq!(pending.items.len(), 1);
    assert_eq!(pending.items[0].entity_id, Uuid::from_u128(103));

    let mut wholesale = row(2);
    wholesale.source_version = 2;
    save(&test.db, &fixture.registry, wholesale).await?;
    let restored = governed.execute_localized_query(request.clone()).await?;
    assert_eq!(restored.exact_count, Some(2));
    assert_eq!(restored.items[0].entity_id, Uuid::from_u128(102));
    assert!(restored.next_cursor.is_some());
    // Both qualifying products have the same retail key. The wholesale
    // channel on Product 102 cannot sort above it: it failed the nested scope.
    request.query.order_by.push(OrderExpr {
        field: retail.clone(),
        direction: OrderDirection::MaxDesc,
    });
    request
        .query
        .fields
        .extend([linked_path(&["variants"], "id"), retail.clone()]);
    let mut forged = fixture
        .registry
        .compile_postgres_localized_page_query(&request)?;
    forged.compiled_mut().many_relations.clear();
    assert!(matches!(
        fixture
            .registry
            .decode_postgres_localized_query_page(&request, &forged, vec![], None),
        Err(crate::PostgresLocalizedQueryDecodeError::Row(
            crate::PostgresQueryDecodeError::ColumnContractMismatch
        ))
    ));
    request.identity_order_direction = OrderDirection::Desc;
    let mut after = None;
    for (id, display) in [(103, "Spanish fallback"), (102, "French display")] {
        request.query.pagination = Pagination::Cursor { first: 1, after };
        let page = governed.execute_localized_query(request.clone()).await?;
        assert_eq!(page.exact_count, Some(2));
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].entity_id, Uuid::from_u128(id));
        assert_eq!(
            page.items[0].fields[0].value,
            IndexValue::String(display.to_owned())
        );
        // Display reads French/Spanish copy but uses the English anchor's
        // linked identities. Projection is not restricted to retail matches.
        let variants = page.items[0]
            .nested_relations
            .iter()
            .find(|group| group.path == [link("variants")])
            .unwrap();
        let expected_variant = Uuid::from_u128(if id == 103 { 14 } else { 13 });
        assert_eq!(variants.items.len(), 1);
        assert_eq!(
            variants.items[0].fields[0].value,
            IndexValue::Uuid(expected_variant)
        );
        assert_eq!(variants.items[0].relations[0].locale, Some(locale()));
        let channels = page.items[0]
            .nested_relations
            .iter()
            .find(|group| group.path == [link("variants"), link("channels")])
            .unwrap();
        let names = channels
            .items
            .iter()
            .map(|item| &item.fields[0].value)
            .collect::<Vec<_>>();
        let mut expected_names = vec![IndexValue::String("retail".to_owned())];
        if id == 102 {
            expected_names.push(IndexValue::String("wholesale".to_owned()));
        }
        assert_eq!(names, expected_names.iter().collect::<Vec<_>>());
        assert!(
            channels
                .items
                .iter()
                .all(|item| item.relations[0].entity_id == Some(expected_variant))
        );
        after = page.next_cursor;
        if let Some(token) = &after {
            let cursor = crate::LocalizedCursorCodec::decode_scoped_for_query(
                token,
                &request,
                &fixture.registry,
            )?;
            assert_eq!(
                cursor.order_values,
                [IndexValue::String("retail".to_owned())]
            );
            let mut changed = request.clone();
            changed.query.order_by[0].direction = OrderDirection::MinDesc;
            assert!(matches!(
                crate::LocalizedCursorCodec::decode_scoped_for_query(
                    token,
                    &changed,
                    &fixture.registry
                ),
                Err(crate::LocalizedCursorValidationError::QueryFingerprintMismatch)
            ));
        }
    }
    assert!(after.is_none());

    let mut shallow = query(
        vec![root_path("id"), linked_path(&["variants"], "id")],
        None,
        vec![],
    );
    shallow.pagination = Pagination::Cursor {
        first: 1,
        after: None,
    };
    let mut same_path = shallow.clone();
    same_path.fields[1] = linked_path(&["variants"], "title");
    let mut deeper = shallow.clone();
    deeper.fields[1] = linked_path(&["variants", "channels"], "name");
    let ordinal_token = governed
        .execute_query(shallow.clone())
        .await?
        .next_cursor
        .unwrap();
    crate::CursorCodec::decode_scoped_for_query(&ordinal_token, &same_path, &fixture.registry)?;
    assert!(matches!(
        crate::CursorCodec::decode_scoped_for_query(&ordinal_token, &deeper, &fixture.registry),
        Err(crate::CursorValidationError::QueryFingerprintMismatch)
    ));

    let folded = |base| LocalizedEntityQuery::new(base, None, None);
    let folded_token = governed
        .execute_localized_query(folded(shallow))
        .await?
        .next_cursor
        .unwrap();
    crate::LocalizedCursorCodec::decode_scoped_for_query(
        &folded_token,
        &folded(same_path),
        &fixture.registry,
    )?;
    assert!(matches!(
        crate::LocalizedCursorCodec::decode_scoped_for_query(
            &folded_token,
            &folded(deeper),
            &fixture.registry
        ),
        Err(crate::LocalizedCursorValidationError::QueryFingerprintMismatch)
    ));
    test.cleanup().await
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_localized_scope_matches_only_on_the_admitted_anchor() -> TestResult<()> {
    let test = PostgresTestDb::setup().await?;
    let fixture = Fixture::new();
    let row = |id| {
        fixture
            .records
            .iter()
            .find(|record| record.key.entity_id == Uuid::from_u128(id))
            .unwrap()
            .clone()
    };
    let localized_row = |id, locale: &str, title: &str| {
        let mut record = row(id);
        record.key.locale = Some(LocaleKey::new(locale).unwrap());
        record
            .fields
            .insert(field_name("title"), IndexValue::String(title.to_owned()));
        record.links.clear();
        record
    };
    let registration = PostgresSchemaRegistrationStore::new(test.db.clone());
    for schema in &fixture.schemas {
        registration.register(TENANT, schema).await?;
    }
    let stale = row(12);
    for mut record in fixture.records.iter().cloned() {
        match record.key.entity_id.as_u128() {
            11 | 13 => record.source_version = 2,
            14 => {
                record.source_version = 2;
                record.fields.insert(
                    field_name("tags"),
                    IndexValue::List(vec![IndexValue::String("clearance".to_owned())]),
                );
            }
            102 => {
                // Its live matching Variant is not sufficient while a sibling is stale.
                record
                    .links
                    .iter_mut()
                    .find(|value| value.name == link("variants"))
                    .unwrap()
                    .targets
                    .push(LinkedEntityKey {
                        schema: stale.key.schema.clone(),
                        entity_id: stale.key.entity_id,
                        locale: stale.key.locale.clone(),
                    });
            }
            _ => {}
        }
        save(&test.db, &fixture.registry, record).await?;
    }
    let mut french_variant = localized_row(13, "fr", "French variant");
    french_variant.source_version = 2;
    let mut split = localized_row(101, "fr", "needle in requested locale");
    // The French row is a full match on its own. The English anchor must not
    // borrow this link to turn its two split Variant matches into one.
    split.links.push(IndexLinkValue {
        name: link("variants"),
        targets: vec![LinkedEntityKey {
            schema: french_variant.key.schema.clone(),
            entity_id: french_variant.key.entity_id,
            locale: french_variant.key.locale.clone(),
        }],
    });
    for record in [
        french_variant,
        split,
        localized_row(102, "fr", "needle in French"),
        localized_row(103, "es", "Spanish description"),
        localized_row(103, "it", "needle in a third locale"),
        localized_row(104, "fr", "needle but no variants"),
    ] {
        save(&test.db, &fixture.registry, record).await?;
    }

    let title = root_path("title");
    let scope = FilterExpr::AnyLinked {
        link: link("variants"),
        predicate: Box::new(FilterExpr::And(vec![
            FilterExpr::Gte(linked_path(&["variants"], "score"), IndexValue::Integer(7)),
            FilterExpr::Contains(
                linked_path(&["variants"], "tags"),
                IndexValue::String("clearance".to_owned()),
            ),
        ])),
    };
    let mut request = query(vec![title.clone()], Some(scope), vec![]);
    request.scope.locale = Some(LocaleKey::new("fr")?);
    request.pagination = Pagination::Cursor {
        first: 1,
        after: None,
    };
    let request = LocalizedEntityQuery::new(
        request,
        Some(LocaleKey::new("es")?),
        Some(FilterExpr::TextLike(title.clone(), "%needle%".to_owned())),
    )
    .with_localized_projection_fields([title]);
    let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
    admissions.register(
        "catalog",
        schema_ref("variant"),
        PostgresQueryEntityAdmission::new("{{entity}}.source_version >= 2")?,
    )?;
    admissions.require_current_link_targets("catalog", schema_ref("product"))?;
    let port = PostgresIndexQueryPort::with_admissions(
        test.db.clone(),
        Arc::clone(&fixture.registry),
        admissions,
    );

    let assert_page = |page: &IndexQueryPage, count, id, title: &str| {
        assert_eq!(page.exact_count, Some(count));
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].entity_id, Uuid::from_u128(id));
        assert_eq!(
            page.items[0].fields[0].value,
            IndexValue::String(title.to_owned())
        );
    };
    let before = port.execute_localized_query(request.clone()).await?;
    assert_page(&before, 1, 103, "Spanish description");
    assert!(!before.has_more);

    let mut refreshed = stale;
    refreshed.source_version = 2;
    save(&test.db, &fixture.registry, refreshed).await?;
    let first = port.execute_localized_query(request.clone()).await?;
    assert_page(&first, 2, 102, "needle in French");
    let token = first.next_cursor.expect("second folded page");

    let mut next = request;
    next.query.pagination = Pagination::Cursor {
        first: 1,
        after: Some(token.clone()),
    };
    let last = port.execute_localized_query(next.clone()).await?;
    assert_page(&last, 2, 103, "Spanish description");
    assert!(!last.has_more);
    next.query.filter = Some(FilterExpr::Not(Box::new(next.query.filter.take().unwrap())));
    assert!(matches!(
        crate::LocalizedCursorCodec::decode_scoped_for_query(&token, &next, &fixture.registry),
        Err(crate::LocalizedCursorValidationError::QueryFingerprintMismatch)
    ));
    test.cleanup().await
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_decimal_aggregate_cursors_keep_exact_keys_nulls_and_ties() -> TestResult<()> {
    use crate::{CursorCodec, CursorCodecError, CursorValidationError};

    let test = PostgresTestDb::setup().await?;
    let mut fixture = Fixture::new();
    let variant = schema_ref("variant");
    let score = field_name("score");
    fixture
        .schemas
        .iter_mut()
        .find(|schema| schema.reference == variant)
        .unwrap()
        .fields
        .iter_mut()
        .find(|field| field.name == score)
        .unwrap()
        .value_type = IndexValueType::Decimal;
    let mut registry = SchemaRegistry::new();
    registry.register_batch(fixture.schemas.clone())?;
    let registry = Arc::new(registry);
    let values = [
        "1000000000000000000.000000002",
        "-1",
        "1000000000000000000.000000001",
        "1000000000000000000.000000001",
    ];
    for record in fixture
        .records
        .iter_mut()
        .filter(|record| record.key.schema == variant)
    {
        let value = Decimal::from_str(values[(record.key.entity_id.as_u128() - 11) as usize])?;
        record
            .fields
            .insert(score.clone(), IndexValue::Decimal(value));
    }
    let registration = PostgresSchemaRegistrationStore::new(test.db.clone());
    for schema in &fixture.schemas {
        registration.register(TENANT, schema).await?;
    }
    for record in &fixture.records {
        save(&test.db, &registry, record.clone()).await?;
    }
    let port = PostgresIndexQueryPort::new(test.db.clone(), Arc::clone(&registry));
    let reference = ReferenceFixture::new(&registry, &fixture.records);
    let linked_score = linked_path(&["variants"], "score");
    let only_positive = FilterExpr::AnyLinked {
        link: link("variants"),
        predicate: Box::new(FilterExpr::Gt(
            linked_score.clone(),
            IndexValue::Decimal(Decimal::ZERO),
        )),
    };
    for (direction, filter, expected) in [
        (OrderDirection::MinAsc, None, &[101_u128, 102, 103, 104][..]),
        (OrderDirection::MinDesc, None, &[104, 102, 103, 101][..]),
        (OrderDirection::MaxAsc, None, &[102, 103, 101, 104][..]),
        (OrderDirection::MaxDesc, None, &[104, 101, 102, 103][..]),
        (
            OrderDirection::MinAsc,
            Some(only_positive),
            &[102, 103, 101][..],
        ),
    ] {
        let mut q = query(
            vec![root_path("id")],
            filter,
            vec![OrderExpr {
                field: linked_score.clone(),
                direction,
            }],
        );
        let mut after = None;
        for (index, &id) in expected.iter().enumerate() {
            q.pagination = Pagination::Cursor { first: 1, after };
            let page = assert_equivalent(&port, &reference, q.clone()).await?;
            assert_eq!(page.exact_count, Some(expected.len() as u64));
            assert_eq!(page.items.len(), 1);
            assert_eq!(page.items[0].entity_id, Uuid::from_u128(id));
            after = page.next_cursor;
            assert_eq!(after.is_some(), index + 1 < expected.len());
            if index == 0 {
                let token = after.as_deref().expect("continuation after first page");
                let cursor = CursorCodec::decode_scoped_for_query(token, &q, &registry)?;
                if id == 104 {
                    assert_eq!(cursor.order_values, [IndexValue::Null]);
                }
                let legacy_raw = CursorCodec::encode(&cursor)?;
                assert!(matches!(
                    CursorCodec::decode_scoped_for_query(&legacy_raw, &q, &registry),
                    Err(CursorValidationError::Codec(
                        CursorCodecError::UnsupportedVersion(_)
                    ))
                ));
                let mut changed = q.clone();
                changed.order_by[0].direction = match direction {
                    OrderDirection::MinAsc => OrderDirection::MaxAsc,
                    OrderDirection::MinDesc => OrderDirection::MaxDesc,
                    OrderDirection::MaxAsc => OrderDirection::MinAsc,
                    OrderDirection::MaxDesc => OrderDirection::MinDesc,
                    _ => unreachable!("fixture only orders by an aggregate"),
                };
                assert!(matches!(
                    CursorCodec::decode_scoped_for_query(token, &changed, &registry),
                    Err(CursorValidationError::QueryFingerprintMismatch)
                ));
                if q.filter.is_some() {
                    changed = q.clone();
                    changed.filter = None;
                    assert!(matches!(
                        CursorCodec::decode_scoped_for_query(token, &changed, &registry),
                        Err(CursorValidationError::QueryFingerprintMismatch)
                    ));
                }
            }
        }
    }
    // The localized cursor uses the same exact SQL key, with its own root
    // identity direction. A null aggregate can continue into a Decimal one.
    let mut ordered = LocalizedEntityQuery::new(
        query(
            vec![root_path("id")],
            None,
            vec![OrderExpr {
                field: linked_score,
                direction: OrderDirection::MaxDesc,
            }],
        ),
        None,
        None,
    )
    .with_identity_order_direction(OrderDirection::Desc);
    let mut after = None;
    for (id, key) in [
        (104, IndexValue::Null),
        (101, IndexValue::Decimal(Decimal::from_str(values[0])?)),
        (103, IndexValue::Decimal(Decimal::from_str(values[2])?)),
        (102, IndexValue::Decimal(Decimal::from_str(values[2])?)),
    ] {
        ordered.query.pagination = Pagination::Cursor { first: 1, after };
        let page = port.execute_localized_query(ordered.clone()).await?;
        assert_eq!(page.exact_count, Some(4));
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].entity_id, Uuid::from_u128(id));
        after = page.next_cursor;
        if let Some(token) = &after {
            let cursor =
                crate::LocalizedCursorCodec::decode_scoped_for_query(token, &ordered, &registry)?;
            assert_eq!(cursor.order_values, [key]);
        }
    }
    assert!(after.is_none());
    test.cleanup().await
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_timestamp_and_decimal_keys_match_reference_through_null_pages() -> TestResult<()>
{
    let test = PostgresTestDb::setup().await?;
    let schema = IndexSchema {
        reference: schema_ref("product"),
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
                "stamp",
                IndexValueType::Timestamp,
                FieldCardinality::One,
                true,
                true,
            ),
            field(
                "amount",
                IndexValueType::Decimal,
                FieldCardinality::One,
                true,
                true,
            ),
            field(
                "rates",
                IndexValueType::Decimal,
                FieldCardinality::Many,
                false,
                false,
            ),
        ],
        links: vec![],
    };
    let mut registry = SchemaRegistry::new();
    registry.register(schema.clone())?;
    let registry = Arc::new(registry);
    PostgresSchemaRegistrationStore::new(test.db.clone())
        .register(TENANT, &schema)
        .await?;
    let decimal = |value: &str| IndexValue::Decimal(Decimal::from_str(value).unwrap());
    let mut records = Vec::new();
    let earlier = "2026-08-01T10:11:12.000000001Z";
    let later = "2026-08-01T10:11:12.000000002Z";
    for (id, stamp, amount) in [
        (
            1,
            timestamp(later),
            decimal("1000000000000000000.000000002"),
        ),
        (
            2,
            timestamp(earlier),
            decimal("1000000000000000000.000000001"),
        ),
        (
            3,
            timestamp("2026-08-01T10:11:12Z"),
            decimal("-0.000000001"),
        ),
        (4, IndexValue::Null, IndexValue::Null),
    ] {
        let id = Uuid::from_u128(id);
        let record = IndexRecord {
            key: EntityKey {
                tenant_id: TENANT,
                schema: schema.reference.clone(),
                entity_id: id,
                locale: Some(locale()),
            },
            source_version: 1,
            fields: BTreeMap::from([
                (field_name("id"), IndexValue::Uuid(id)),
                (field_name("stamp"), stamp),
                (field_name("amount"), amount),
                (
                    field_name("rates"),
                    IndexValue::List(vec![decimal("0.10000")]),
                ),
            ]),
            links: vec![],
        };
        save(&test.db, &registry, record.clone()).await?;
        records.push(record);
    }
    let port = PostgresIndexQueryPort::new(test.db.clone(), registry.clone());
    let reference = ReferenceFixture::new(&registry, &records);
    for field in ["amount", "stamp"] {
        for direction in [OrderDirection::Asc, OrderDirection::Desc] {
            let mut q = query(
                vec![root_path("id"), root_path("stamp"), root_path("amount")],
                Some(FilterExpr::Contains(root_path("rates"), decimal("0.1"))),
                vec![OrderExpr {
                    field: root_path(field),
                    direction,
                }],
            );
            let expected_ids = match direction {
                OrderDirection::Asc => [3, 2, 1, 4],
                OrderDirection::Desc => [4, 1, 2, 3],
                _ => unreachable!("fixture only orders by scalar direction"),
            };
            let mut after = None;
            for (page, id) in expected_ids.into_iter().enumerate() {
                q.pagination = Pagination::Cursor { first: 1, after };
                let result = assert_equivalent(&port, &reference, q.clone()).await?;
                assert_eq!(result.exact_count, Some(4));
                assert_eq!(result.items.len(), 1);
                assert_eq!(result.items[0].entity_id, Uuid::from_u128(id));
                after = result.next_cursor;
                assert_eq!(after.is_some(), page < 3);
            }
        }
    }
    for filter in [
        FilterExpr::Eq(root_path("stamp"), timestamp(earlier)),
        FilterExpr::Not(Box::new(FilterExpr::Lt(
            root_path("stamp"),
            timestamp(later),
        ))),
    ] {
        assert_equivalent(
            &port,
            &reference,
            query(vec![root_path("id")], Some(filter), vec![]),
        )
        .await?;
    }
    test.cleanup().await
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_nested_locale_identity_and_target_admission_agree_in_page_and_count()
-> TestResult<()> {
    let test = PostgresTestDb::setup().await?;
    let fixture = Fixture::new();
    for schema in &fixture.schemas {
        PostgresSchemaRegistrationStore::new(test.db.clone())
            .register(TENANT, schema)
            .await?;
    }
    let mut records = fixture.records;
    let mut translated = records
        .iter()
        .find(|record| record.key.entity_id == Uuid::from_u128(11))
        .unwrap()
        .clone();
    translated.key.locale = Some(LocaleKey::new("fr")?);
    let french_title = IndexValue::String("French-only variant title".to_owned());
    translated
        .fields
        .insert(field_name("title"), french_title.clone());
    let root_id = Uuid::from_u128(101);
    let root = records
        .iter_mut()
        .find(|record| record.key.entity_id == root_id)
        .unwrap();
    root.links
        .iter_mut()
        .find(|link_value| link_value.name == link("variants"))
        .unwrap()
        .targets
        .push(LinkedEntityKey {
            schema: translated.key.schema.clone(),
            entity_id: translated.key.entity_id,
            locale: translated.key.locale.clone(),
        });
    records.push(translated);
    for record in records.iter().cloned() {
        save(&test.db, &fixture.registry, record).await?;
    }
    let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
    admissions.register(
        "catalog",
        schema_ref("variant"),
        PostgresQueryEntityAdmission::new("{{entity}}.source_version < 2")?,
    )?;
    let owner_only_port = PostgresIndexQueryPort::with_admissions(
        test.db.clone(),
        fixture.registry.clone(),
        admissions.clone(),
    );
    admissions.require_current_link_targets("catalog", schema_ref("product"))?;
    let port = PostgresIndexQueryPort::with_admissions(
        test.db.clone(),
        fixture.registry.clone(),
        admissions,
    );
    let reference = ReferenceFixture::new(&fixture.registry, &records);
    let filter = Some(FilterExpr::Eq(root_path("id"), IndexValue::Uuid(root_id)));
    let linked_query = query(
        vec![root_path("id"), linked_path(&["variants"], "title")],
        filter.clone(),
        vec![],
    );
    let initial = assert_equivalent(&port, &reference, linked_query.clone()).await?;
    assert_eq!(initial.exact_count, Some(1));
    let translations = initial.items[0].nested_relations[0]
        .items
        .iter()
        .filter_map(|item| item.relations.first())
        .filter(|relation| relation.entity_id == Some(Uuid::from_u128(11)))
        .map(|relation| relation.locale.as_ref().unwrap().as_str())
        .collect::<Vec<_>>();
    assert_eq!(translations, ["en-US", "fr"]);

    let title_query = query(
        vec![root_path("id")],
        Some(FilterExpr::Eq(
            linked_path(&["variants"], "title"),
            french_title,
        )),
        vec![],
    );
    let matching = owner_only_port.execute_query(title_query.clone()).await?;
    assert_eq!(matching.exact_count, Some(1));
    assert_eq!(matching.items[0].entity_id, root_id);

    test.db.execute_unprepared("UPDATE index_entities SET source_version=2 WHERE entity_name='variant' AND locale_key='fr'").await?;
    let stale_match = owner_only_port.execute_query(title_query).await?;
    assert_eq!(stale_match.exact_count, Some(0));
    assert!(stale_match.items.is_empty());

    // Without the separate availability policy the root remains visible, but
    // projection must omit the stale translation just as filtering does.
    let owner_only = owner_only_port.execute_query(linked_query.clone()).await?;
    assert_eq!(owner_only.exact_count, Some(1));
    let nested = &owner_only.items[0].nested_relations[0].items;
    assert!(
        nested
            .iter()
            .flat_map(|item| &item.relations)
            .all(|relation| {
                relation
                    .locale
                    .as_ref()
                    .is_none_or(|locale| locale.as_str() != "fr")
            })
    );
    let excluded = port.execute_query(linked_query.clone()).await?;
    assert_eq!(excluded.exact_count, Some(0));
    assert!(excluded.items.is_empty());
    let mut scalar_walk = query(vec![root_path("id")], None, vec![]);
    scalar_walk.pagination = Pagination::Cursor {
        first: 1,
        after: None,
    };
    let mut variant_walk = scalar_walk.clone();
    variant_walk
        .fields
        .push(linked_path(&["variants"], "title"));
    let scalar_page = port.execute_query(scalar_walk.clone()).await?;
    let variant_page = port.execute_query(variant_walk.clone()).await?;
    assert_eq!(scalar_page.exact_count, Some(4));
    assert_eq!(scalar_page.items[0].entity_id, root_id);
    assert_eq!(variant_page.exact_count, Some(3));
    assert_eq!(variant_page.items[0].entity_id, Uuid::from_u128(102));
    for (mut changed, cursor) in [
        (scalar_walk, variant_page.next_cursor.clone()),
        (variant_walk.clone(), scalar_page.next_cursor),
    ] {
        assert!(cursor.is_some());
        changed.pagination = Pagination::Cursor {
            first: 1,
            after: cursor,
        };
        let result = port.execute_query(changed).await;
        assert!(
            matches!(
                result,
                Err(IndexQueryExecutionError::Build(
                    crate::PostgresQueryPageBuildError::Query(
                        crate::PostgresQueryBuildError::Cursor(
                            crate::CursorValidationError::QueryFingerprintMismatch
                        ),
                    )
                ))
            ),
            "cursor crossed different link sets: {result:?}"
        );
    }
    variant_walk.fields[1] = linked_path(&["variants"], "score");
    variant_walk.pagination = Pagination::Cursor {
        first: 1,
        after: variant_page.next_cursor,
    };
    let continued = port.execute_query(variant_walk).await?;
    assert_eq!(continued.exact_count, Some(3));
    assert_eq!(continued.items[0].entity_id, Uuid::from_u128(103));

    const STALE_TARGET: &str = "UPDATE index_entities SET source_version=1, schema_fingerprint=repeat('0',64) WHERE entity_name='variant' AND locale_key='fr'";
    let rejected = test
        .db
        .execute_unprepared(STALE_TARGET)
        .await
        .expect_err("normal storage must reject an unregistered fingerprint");
    assert!(matches!(
        rejected.sql_err(),
        Some(sea_orm::SqlErr::ForeignKeyConstraintViolation(message))
            if message.contains("fk_index_entities_schema")
    ));
    // Only in this disposable test schema: force an otherwise impossible stale
    // fingerprint to exercise defense in depth in the page and exact count.
    test.db
        .execute_unprepared("ALTER TABLE index_entities DROP CONSTRAINT fk_index_entities_schema")
        .await?;
    assert_eq!(
        test.db
            .execute_unprepared(STALE_TARGET)
            .await?
            .rows_affected(),
        1
    );
    let excluded = port.execute_query(linked_query).await?;
    assert_eq!(excluded.exact_count, Some(0));
    assert!(excluded.items.is_empty());
    assert_eq!(
        port.execute_query(query(vec![root_path("id")], filter, vec![]))
            .await?
            .exact_count,
        Some(1)
    );
    test.cleanup().await
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_owner_rule_keeps_its_local_alias_in_page_and_count() -> TestResult<()> {
    let test = PostgresTestDb::setup().await?;
    let result = exercise_owner_rule_local_alias(&test).await;
    let cleanup = test.cleanup().await;
    result?;
    cleanup
}

async fn exercise_owner_rule_local_alias(test: &PostgresTestDb) -> TestResult<()> {
    let fixture = Fixture::new();
    let registration = PostgresSchemaRegistrationStore::new(test.db.clone());
    for schema in &fixture.schemas {
        registration.register(TENANT, schema).await?;
    }
    for record in fixture.records.iter().cloned() {
        save(&test.db, &fixture.registry, record).await?;
    }
    let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
    // The owner subquery uses a local alias that also happens to be a
    // compiler-generated alias for the outer Channel join.
    admissions.register(
        "catalog",
        schema_ref("product"),
        PostgresQueryEntityAdmission::new(
            r#"{{entity}}.source_version > 0 AND EXISTS (
                SELECT 1 FROM (VALUES (FALSE)) AS "t1"(is_deleted) WHERE "t1".is_deleted = FALSE
            )"#,
        )?,
    )?;
    let reference = ReferenceFixture::new(&fixture.registry, &fixture.records);
    let linked = query(
        vec![root_path("id"), linked_path(&["channel"], "name")],
        None,
        vec![],
    );
    for availability in [false, true] {
        if availability {
            admissions.require_current_link_targets("catalog", schema_ref("product"))?;
        }
        let port = PostgresIndexQueryPort::with_admissions(
            test.db.clone(),
            fixture.registry.clone(),
            admissions.clone(),
        );
        let page = assert_equivalent(&port, &reference, linked.clone()).await?;
        assert_eq!(page.exact_count, Some(4));
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_exact_count_preserves_projected_link_availability() -> TestResult<()> {
    let test = PostgresTestDb::setup().await?;
    let result = exercise_projected_link_count(&test).await;
    let cleanup = test.cleanup().await;
    result?;
    cleanup
}

async fn exercise_projected_link_count(test: &PostgresTestDb) -> TestResult<()> {
    let fixture = Fixture::new();
    let registration = PostgresSchemaRegistrationStore::new(test.db.clone());
    for schema in &fixture.schemas {
        registration.register(TENANT, schema).await?;
    }
    for mut record in fixture.records {
        if (record.key.schema == schema_ref("channel")
            && record.key.entity_id == Uuid::from_u128(1))
            || (record.key.schema == schema_ref("variant")
                && record.key.entity_id != Uuid::from_u128(12))
        {
            record.source_version = 2;
        }
        save(&test.db, &fixture.registry, record).await?;
    }
    let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
    admissions.register(
        "catalog",
        schema_ref("channel"),
        PostgresQueryEntityAdmission::new("{{entity}}.source_version >= 2")?,
    )?;
    admissions.register(
        "catalog",
        schema_ref("variant"),
        PostgresQueryEntityAdmission::new("{{entity}}.source_version >= 2")?,
    )?;
    admissions.require_current_link_targets("catalog", schema_ref("product"))?;
    let port =
        PostgresIndexQueryPort::with_admissions(test.db.clone(), fixture.registry, admissions);

    let mut request = query(
        vec![root_path("id"), linked_path(&["channel"], "name")],
        None,
        vec![],
    );
    request.pagination = Pagination::Cursor {
        first: 1,
        after: None,
    };
    for filter in [
        None,
        Some(FilterExpr::Eq(
            linked_path(&["channel"], "name"),
            IndexValue::String("retail".to_owned()),
        )),
    ] {
        request.filter = filter;
        let page = port.execute_query(request.clone()).await?;
        assert_eq!(page.exact_count, Some(2));
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].entity_id, Uuid::from_u128(101));
        assert!(page.next_cursor.is_some());
    }
    // A filter-only scope must activate link availability for page and count.
    // Product 101 has a matching Variant but also a stale Variant on this link.
    request.fields = vec![root_path("id")];
    request.filter = Some(FilterExpr::AnyLinked {
        link: link("variants"),
        predicate: Box::new(FilterExpr::Gte(
            linked_path(&["variants"], "score"),
            IndexValue::Integer(7),
        )),
    });
    let page = port.execute_query(request).await?;
    assert_eq!(page.exact_count, Some(2));
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].entity_id, Uuid::from_u128(102));
    assert!(page.next_cursor.is_some());
    Ok(())
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_linked_schema_readiness_is_tenant_scoped_across_promotion() -> TestResult<()> {
    let test = PostgresTestDb::setup().await?;
    let outcome: TestResult<()> =
        async {
            let fixture = Fixture::new();
            let product_ref = schema_ref("product");
            let variant_ref = schema_ref("variant");
            let product = &fixture.registry.get(&product_ref).unwrap().schema;
            let variant = &fixture.registry.get(&variant_ref).unwrap().schema;
            let registration = PostgresSchemaRegistrationStore::new(test.db.clone());
            registration.register(TENANT, product).await?;
            let other_tenant = Uuid::new_v4();
            test.db
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "INSERT INTO tenants (id) VALUES ($1)",
                    [other_tenant.into()],
                ))
                .await?;
            registration.register(other_tenant, variant).await?;

            let port = PostgresIndexQueryPort::new(test.db.clone(), fixture.registry.clone());
            let scalar = query(vec![root_path("id")], None, vec![]);
            let mut ordered = query(
                vec![root_path("id")],
                None,
                vec![OrderExpr {
                    field: linked_path(&["variants"], "score"),
                    direction: OrderDirection::MinAsc,
                }],
            );
            ordered.pagination = Pagination::Offset {
                limit: 10,
                offset: 0,
            };
            let linked = [
                query(vec![linked_path(&["variants"], "title")], None, vec![]),
                query(
                    vec![root_path("id")],
                    Some(FilterExpr::Eq(
                        linked_path(&["variants"], "title"),
                        IndexValue::String("blue".to_owned()),
                    )),
                    vec![],
                ),
                ordered,
            ];
            for request in &linked {
                assert!(matches!(
                    port.execute_query(request.clone()).await,
                    Err(IndexQueryExecutionError::SchemaNotReady {
                        reference,
                        reason: PersistedSchemaReadinessFailure::Missing,
                    }) if reference == variant_ref
                ));
            }
            assert_eq!(
                port.execute_query(scalar.clone()).await?.exact_count,
                Some(0)
            );

            registration.register(TENANT, variant).await?;
            let mut next_variant = variant.clone();
            next_variant.reference.version = SchemaVersion::new(2);
            let mut next_product = product.clone();
            next_product.reference.version = SchemaVersion::new(2);
            for relation in &mut next_product.links {
                if relation.target_schema == variant_ref {
                    relation.target_schema = next_variant.reference.clone();
                }
            }
            let mut next_registry = SchemaRegistry::new();
            let channel = &fixture.registry.get(&schema_ref("channel")).unwrap().schema;
            next_registry.register_batch([
                channel.clone(),
                next_variant.clone(),
                next_product.clone(),
            ])?;
            let next_registry = Arc::new(next_registry);
            registration.register(TENANT, &next_variant).await?;
            registration.register(TENANT, &next_product).await?;

            let root_id = Uuid::from_u128(101);
            let new_title = IndexValue::String("navy".to_owned());
            for mut record in fixture.records.into_iter().filter(|record| {
                record.key.schema == variant_ref || record.key.entity_id == root_id
            }) {
                // The channel schema belongs to a different query path; leave it unregistered.
                record
                    .links
                    .retain(|relation| relation.name == link("variants"));
                save(&test.db, &fixture.registry, record.clone()).await?;
                if record.key.schema == variant_ref {
                    record.key.schema = next_variant.reference.clone();
                    if record.key.entity_id == Uuid::from_u128(11) {
                        record.fields.insert(field_name("title"), new_title.clone());
                    }
                } else {
                    record.key.schema = next_product.reference.clone();
                    for target in record.links.iter_mut().flat_map(|link| &mut link.targets) {
                        target.schema = next_variant.reference.clone();
                    }
                }
                save(&test.db, &next_registry, record).await?;
            }

            let variant_title = linked_path(&["variants"], "title");
            let mut migrated_query = query(
                vec![root_path("id"), variant_title.clone()],
                Some(FilterExpr::Eq(variant_title, new_title)),
                vec![],
            );
            let old_graph_match = port.execute_query(migrated_query.clone()).await?;
            assert_eq!(old_graph_match.exact_count, Some(0));
            assert!(old_graph_match.items.is_empty());
            migrated_query.schema = next_product.reference.clone();
            let staged_port = PostgresIndexQueryPort::new(test.db.clone(), next_registry.clone());
            let staged_page = staged_port.execute_query(migrated_query.clone()).await?;
            assert_eq!(staged_page.exact_count, Some(1));
            assert_eq!(staged_page.items.len(), 1);
            assert_eq!(staged_page.items[0].entity_id, root_id);

            for request in &linked {
                let page = port.execute_query(request.clone()).await?;
                assert_eq!(page.exact_count, Some(1));
                assert_eq!(page.items.len(), 1);
                assert_eq!(page.items[0].entity_id, root_id);
            }

            registration.register_current(TENANT, &next_variant).await?;
            for request in linked {
                assert!(matches!(
                    port.execute_query(request).await,
                    Err(IndexQueryExecutionError::SchemaNotReady {
                        reference,
                        reason: PersistedSchemaReadinessFailure::Inactive,
                    }) if reference == variant_ref
                ));
            }
            let page = port.execute_query(scalar.clone()).await?;
            assert_eq!(page.exact_count, Some(1));
            assert_eq!(page.items[0].entity_id, root_id);

            registration.register_current(TENANT, &next_product).await?;
            assert!(matches!(
                port.execute_query(scalar).await,
                Err(IndexQueryExecutionError::SchemaNotReady {
                    reference,
                    reason: PersistedSchemaReadinessFailure::Inactive,
                }) if reference == product_ref
            ));
            let current_port = PostgresIndexQueryPort::new(test.db.clone(), next_registry);
            assert_eq!(
                current_port.execute_query(migrated_query).await?,
                staged_page
            );
            Ok(())
        }
        .await;
    let cleanup = test.cleanup().await;
    outcome?;
    cleanup
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_localized_page_and_count_share_snapshot_during_delete() -> TestResult<()> {
    let test = PostgresTestDb::setup().await?;
    let outcome = exercise_localized_snapshot_during_delete(&test).await;
    let cleanup = test.cleanup().await;
    outcome?;
    cleanup
}

async fn exercise_localized_snapshot_during_delete(test: &PostgresTestDb) -> TestResult<()> {
    let fixture = Fixture::new();
    let mut record = fixture
        .records
        .into_iter()
        .find(|record| record.key.entity_id == Uuid::from_u128(101))
        .unwrap();
    record.links.clear();
    let schema = &fixture.registry.get(&record.key.schema).unwrap().schema;
    PostgresSchemaRegistrationStore::new(test.db.clone())
        .register(TENANT, schema)
        .await?;
    save(&test.db, &fixture.registry, record.clone()).await?;

    let writer = test.db.begin().await?;
    let writer_pid: i32 = writer
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await?
        .ok_or("missing writer PID")?
        .try_get("", "pid")?;
    writer
        .execute_unprepared(&format!("SELECT pg_advisory_xact_lock({writer_pid}, 0)"))
        .await?;
    let mut admissions = PostgresIndexQueryAdmissionCatalog::new();
    // Block inside SQL execution, after the page snapshot has been taken.
    // The writer can still change index_entities without blocking on the reader.
    admissions.register(
        "catalog",
        schema.reference.clone(),
        PostgresQueryEntityAdmission::new(format!(
            "{{{{entity}}}}.entity_id IS NOT NULL AND EXISTS (SELECT 1 FROM pg_advisory_xact_lock_shared({writer_pid}, 0))"
        ))?,
    )?;
    let port = PostgresIndexQueryPort::with_admissions(
        test.db.clone(),
        fixture.registry.clone(),
        admissions,
    );
    let query = LocalizedEntityQuery::new(query(vec![root_path("id")], None, vec![]), None, None);
    let read = port.execute_localized_query(query.clone());
    tokio::pin!(read);

    let blocked = tokio::time::timeout(Duration::from_secs(1), async {
        let mut poll = tokio::time::interval(Duration::from_millis(10));
        loop {
            poll.tick().await;
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_locks
                 WHERE locktype = 'advisory' AND NOT granted AND $1 = ANY(pg_blocking_pids(pid)))",
            )
            .bind(writer_pid)
            .fetch_one(test.db.get_postgres_connection_pool())
            .await?;
            if waiting {
                return Ok::<_, sqlx::Error>(());
            }
        }
    });
    tokio::select! {
        result = &mut read => return Err(format!("page returned before the concurrent delete: {result:?}").into()),
        observed = blocked => observed??,
    }

    let delivery = MutationDelivery::from_event(
        "query-hardening",
        IndexMutation::Delete {
            event_id: Uuid::new_v4(),
            key: record.key.clone(),
            source_version: record.source_version + 1,
        },
    )?;
    PostgresMutationStore::new(test.db.clone())
        .apply_in_transaction(&writer, &fixture.registry, &delivery)
        .await?;
    writer.commit().await?;

    let page = read.await?;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].entity_id, record.key.entity_id);
    assert_eq!(page.exact_count, Some(1));
    let fresh = port.execute_localized_query(query).await?;
    assert!(fresh.items.is_empty());
    assert_eq!(fresh.exact_count, Some(0));
    Ok(())
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_oversized_lookahead_does_not_reject_the_current_page() -> TestResult<()> {
    let test = PostgresTestDb::setup().await?;
    let outcome = exercise_oversized_lookahead(&test).await;
    let cleanup = test.cleanup().await;
    outcome?;
    cleanup
}

async fn exercise_oversized_lookahead(test: &PostgresTestDb) -> TestResult<()> {
    let fixture = Fixture::new();
    let registration = PostgresSchemaRegistrationStore::new(test.db.clone());
    for schema in &fixture.schemas {
        registration.register(TENANT, schema).await?;
    }
    for mut record in fixture.records {
        if matches!(record.key.entity_id.as_u128(), 13 | 102) {
            record.fields.insert(
                field_name("title"),
                IndexValue::String("x".repeat(132 * 1024)),
            );
        }
        save(&test.db, &fixture.registry, record).await?;
    }

    let port = PostgresIndexQueryPort::new(test.db.clone(), fixture.registry);
    for (path, stage) in [
        (linked_path(&["variants"], "title"), "nested projection"),
        (root_path("title"), "projected value"),
    ] {
        let localized = path.links().is_empty();
        let run = |q| async {
            if localized {
                port.execute_localized_query(LocalizedEntityQuery::new(q, None, None))
                    .await
            } else {
                port.execute_query(q).await
            }
        };
        let mut request = query(vec![root_path("id"), path], None, vec![]);
        request.pagination = Pagination::Cursor {
            first: 1,
            after: None,
        };
        let first = run(request.clone()).await?;
        assert_eq!(first.exact_count, Some(4));
        assert_eq!(first.items.len(), 1);
        assert_eq!(first.items[0].entity_id, Uuid::from_u128(101));
        let cursor = first.next_cursor.expect("a second row exists");
        request.pagination = Pagination::Cursor {
            first: 1,
            after: Some(cursor),
        };
        assert!(matches!(
            run(request.clone()).await,
            Err(IndexQueryExecutionError::BudgetExceeded { stage: actual }) if actual == stage
        ));

        request.pagination = Pagination::Offset {
            limit: 1,
            offset: 0,
        };
        let offset = run(request).await?;
        assert_eq!(offset.items, first.items);
        assert_eq!(offset.exact_count, first.exact_count);
        assert!(offset.has_more);
        assert!(offset.next_cursor.is_none());
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_nested_projection_over_budget_returns_no_partial_page() -> TestResult<()> {
    let test = PostgresTestDb::setup().await?;
    let fixture = Fixture::new();
    let registration = PostgresSchemaRegistrationStore::new(test.db.clone());
    for schema in &fixture.schemas {
        registration.register(TENANT, schema).await?;
    }
    let mut record = fixture
        .records
        .iter()
        .find(|r| r.key.entity_id == Uuid::from_u128(11))
        .unwrap()
        .clone();
    record.fields.insert(
        field_name("title"),
        IndexValue::String("x".repeat(132 * 1024)),
    );
    save(&test.db, &fixture.registry, record).await?;
    let root = fixture
        .records
        .iter()
        .find(|r| r.key.entity_id == Uuid::from_u128(101))
        .unwrap()
        .clone();
    save(&test.db, &fixture.registry, root).await?;
    let port = PostgresIndexQueryPort::new(test.db.clone(), fixture.registry);
    let request = query(
        vec![root_path("id"), linked_path(&["variants"], "title")],
        None,
        vec![],
    );
    let ordinary = port.execute_query(request.clone()).await;
    let localized = port
        .execute_localized_query(LocalizedEntityQuery::new(request, None, None))
        .await;
    for over_budget in [ordinary, localized] {
        assert!(matches!(
            over_budget,
            Err(IndexQueryExecutionError::BudgetExceeded {
                stage: "nested projection"
            })
        ));
    }
    test.cleanup().await
}

fn has_index(node: &Value, name: &str) -> bool {
    match node {
        Value::Object(entries) => {
            entries.get("Index Name").and_then(Value::as_str) == Some(name)
                || entries.values().any(|child| has_index(child, name))
        }
        Value::Array(entries) => entries.iter().any(|child| has_index(child, name)),
        _ => false,
    }
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_compiled_queries_use_owned_btree_and_gin_in_custom_and_generic_plans()
-> TestResult<()> {
    let test = PostgresTestDb::setup().await?;
    let schema = IndexSchema {
        reference: schema_ref("product"),
        locale_mode: LocaleMode::Required,
        fields: vec![
            field(
                "id",
                IndexValueType::Uuid,
                FieldCardinality::One,
                false,
                false,
            ),
            field(
                "score",
                IndexValueType::Integer,
                FieldCardinality::One,
                false,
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
        links: vec![],
    };
    PostgresSchemaRegistrationStore::new(test.db.clone())
        .register(TENANT, &schema)
        .await?;
    let mut registry = SchemaRegistry::new();
    registry.register(schema.clone())?;
    let fingerprint = schema.fingerprint()?;
    // Dense common tags, sparse sought tags. IDs and scores intentionally do not correlate.
    test.db.execute_unprepared(&format!(
        "INSERT INTO index_entities (tenant_id, module_name, entity_name, schema_version, entity_id, locale_key,
                source_version, schema_fingerprint, record_fingerprint, payload)
         SELECT '{TENANT}', 'catalog', 'product', 1, md5(n::text)::uuid, '{LOCALE}', 1,
                '{fingerprint}', repeat('0',64), jsonb_build_object(
                    'score', jsonb_build_object('type','integer','value',n),
                    'id', jsonb_build_object('type','uuid','value',md5(n::text)::uuid),
                    'tags', jsonb_build_object('type','list','value',jsonb_build_array(jsonb_build_object(
                        'type','string','value', CASE WHEN n % 5000 = 0 THEN 'rare' ELSE 'common' END))))
         FROM generate_series(1, 20000) n"
    )).await?;
    let plan = SecondaryIndexPlan::from_schema(TENANT, &schema)?;
    let manager = PostgresSecondaryIndexManager::new(test.db.clone());
    let field_spec = |field: &str| {
        plan.indexes()
            .iter()
            .find(|spec| spec.field_name().as_str() == field)
            .unwrap()
    };
    for field in ["score", "tags"] {
        let req = SecondaryIndexRequest::new(
            field_spec(field).clone(),
            SecondaryIndexOperation::Ensure,
            "m4-plan-regression",
            Duration::from_secs(60),
        )?;
        assert!(manager.operate(&req).await?.is_some());
    }
    test.db.execute_unprepared("ANALYZE index_entities").await?;
    let range = registry.compile_postgres_query(&query(
        vec![root_path("id")],
        Some(FilterExpr::Gt(
            root_path("score"),
            IndexValue::Integer(19990),
        )),
        vec![OrderExpr {
            field: root_path("score"),
            direction: OrderDirection::Asc,
        }],
    ))?;
    let membership = registry.compile_postgres_query(&query(
        vec![root_path("id")],
        Some(FilterExpr::Contains(
            root_path("tags"),
            IndexValue::String("rare".to_owned()),
        )),
        vec![],
    ))?;
    let membership_count = membership.exact_count.expect("exact count requested");
    let tx = test.db.begin().await?;
    tx.execute_unprepared(&format!("PREPARE score_query AS {}", range.sql))
        .await?;
    // A small ordered page can favor a btree over GIN plus sorting. Use the real
    // exact-count query to verify containment index use without that competing order.
    tx.execute_unprepared(&format!("PREPARE tags_count AS {}", membership_count.sql))
        .await?;
    let count = r#"tags_count('en-US', '[{"type":"string","value":"rare"}]'::jsonb)"#;
    for mode in ["force_custom_plan", "force_generic_plan"] {
        tx.execute_unprepared(&format!("SET LOCAL plan_cache_mode = {mode}"))
            .await?;
        for (field, execution) in [
            ("score", "score_query('en-US', 19990, 10)"),
            ("tags", count),
        ] {
            let row = tx
                .query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    format!("EXPLAIN (FORMAT JSON) EXECUTE {execution}"),
                ))
                .await?
                .unwrap();
            let plan: Value = row.try_get("", "QUERY PLAN")?;
            assert!(
                has_index(&plan, field_spec(field).index_name()),
                "{mode} {field}: {plan}"
            );
        }
        let row = tx
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                format!("EXECUTE {count}"),
            ))
            .await?
            .expect("exact count row");
        assert_eq!(row.try_get::<i64>("", "__exact_count")?, 4, "{mode}");
    }
    tx.execute_unprepared("DEALLOCATE score_query; DEALLOCATE tags_count")
        .await?;
    tx.commit().await?;
    test.cleanup().await
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_ensure_only_recovers_unmarked_create_with_original_job_intent() -> TestResult<()>
{
    let test = PostgresTestDb::setup().await?;
    let fixture = Fixture::new();
    let schema = fixture
        .schemas
        .iter()
        .find(|schema| schema.reference == schema_ref("product"))
        .unwrap();
    PostgresSchemaRegistrationStore::new(test.db.clone())
        .register(TENANT, schema)
        .await?;
    let plan = SecondaryIndexPlan::from_schema(TENANT, schema)?;
    let spec = plan
        .indexes()
        .iter()
        .find(|spec| spec.field_name().as_str() == "score")
        .unwrap();
    let request = |worker| {
        SecondaryIndexRequest::new(
            spec.clone(),
            SecondaryIndexOperation::Ensure,
            worker,
            Duration::from_secs(60),
        )
    };
    let manager = PostgresSecondaryIndexManager::new(test.db.clone());
    let SecondaryIndexClaimOutcome::Acquired(lease) = manager.claim(&request("first")?).await?
    else {
        panic!("ensure did not acquire original job");
    };
    test.db
        .execute_unprepared(&spec.create_statement(DbBackend::Postgres)?)
        .await?;
    assert!(matches!(
        manager.execute(&lease).await,
        Err(SecondaryIndexError::IndexOwnershipConflict { .. })
    ));
    // Simulate the durable boundary after a reserved CREATE succeeds, before the ownership
    // marker and success transition. The same definition without its reservation is refused above.
    let pool = test.db.get_postgres_connection_pool();
    let oid: i64 = sqlx::query_scalar("SELECT 'index_entities'::regclass::bigint")
        .fetch_one(pool)
        .await?;
    sqlx::query("UPDATE index_jobs SET cursor=$1, lease_expires_at=clock_timestamp() - INTERVAL '1 second' WHERE tenant_id=$2 AND job_id=$3")
        .bind(json!({"phase":"creating_index", "table_oid":oid, "definition_hash":spec.definition_hash()}))
        .bind(TENANT).bind(lease.job_id()).execute(pool).await?;
    let retire = SecondaryIndexRequest::new(
        spec.clone(),
        SecondaryIndexOperation::Retire,
        "retire-during-ensure",
        Duration::from_secs(60),
    )?;
    assert!(matches!(
        manager.claim(&retire).await?,
        SecondaryIndexClaimOutcome::Busy
    ));
    let SecondaryIndexClaimOutcome::Acquired(reclaimed) =
        manager.claim(&request("second")?).await?
    else {
        panic!("existing job must be reclaimable");
    };
    assert_eq!(reclaimed.job_id(), lease.job_id());
    assert_eq!(reclaimed.attempt_count(), lease.attempt_count() + 1);
    assert!(matches!(
        manager.execute(&reclaimed).await?,
        crate::SecondaryIndexExecutionOutcome::Ready { created: false, .. }
    ));
    manager.succeed(&reclaimed).await?;
    test.cleanup().await
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn dropped_postgres_ensure_can_be_reclaimed_without_reusing_its_ddl_session() -> TestResult<()>
{
    let test = PostgresTestDb::setup().await?;
    let fixture = Fixture::new();
    let schema = fixture
        .schemas
        .iter()
        .find(|schema| schema.reference == schema_ref("product"))
        .unwrap();
    PostgresSchemaRegistrationStore::new(test.db.clone())
        .register(TENANT, schema)
        .await?;
    let plan = SecondaryIndexPlan::from_schema(TENANT, schema)?;
    let spec = plan
        .indexes()
        .iter()
        .find(|spec| spec.field_name().as_str() == "score")
        .unwrap();
    let request = |worker| {
        SecondaryIndexRequest::new(
            spec.clone(),
            SecondaryIndexOperation::Ensure,
            worker,
            Duration::from_secs(90),
        )
    };
    let manager = PostgresSecondaryIndexManager::new(test.db.clone());
    let pool = test.db.get_postgres_connection_pool();
    let blocker = test.db.begin().await?;
    // Permit read-only definition verification, but hold CREATE INDEX CONCURRENTLY at
    // its physical table lock after the job has durably recorded creation intent.
    blocker
        .execute_unprepared("LOCK TABLE index_entities IN SHARE UPDATE EXCLUSIVE MODE")
        .await?;
    let first = request("interrupted-ensure")?;
    let task = tokio::spawn({
        let manager = manager.clone();
        async move { manager.operate(&first).await }
    });
    let observed = tokio::time::timeout(Duration::from_secs(10), async {
        let mut poll = tokio::time::interval(Duration::from_millis(20));
        loop {
            poll.tick().await;
            let blocked = sqlx::query_as::<_, (Uuid, i32)>(
                "SELECT j.job_id, l.pid FROM index_jobs AS j
                 JOIN pg_catalog.pg_locks AS l ON l.relation = to_regclass('index_entities')
                   AND l.mode = 'ShareUpdateExclusiveLock' AND NOT l.granted AND l.pid IS NOT NULL
                 WHERE j.tenant_id = $1 AND j.kind = 'secondary_index'
                   AND j.state = 'running' AND j.cursor->>'phase' = 'creating_index'",
            )
            .bind(TENANT)
            .fetch_optional(pool)
            .await?;
            if let Some(blocked) = blocked {
                return Ok::<_, sqlx::Error>(blocked);
            }
        }
    })
    .await;
    task.abort();
    assert!(
        task.await
            .expect_err("the DDL request was dropped while blocked")
            .is_cancelled()
    );
    blocker.rollback().await?;
    let (job_id, discarded_pid) = observed??;
    // A pool returning the cancelled connection (rather than closing it) would leave this
    // backend alive. Observe its exit independently of whether PostgreSQL finished CREATE.
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut poll = tokio::time::interval(Duration::from_millis(20));
        loop {
            poll.tick().await;
            let still_open: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_stat_activity WHERE pid = $1)",
            )
            .bind(discarded_pid)
            .fetch_one(pool)
            .await?;
            if !still_open {
                return Ok::<_, sqlx::Error>(());
            }
        }
    })
    .await??;

    // Simulate clock passage rather than waiting for the 90-second lease in this regression.
    let expired = sqlx::query(
        "UPDATE index_jobs SET lease_expires_at = clock_timestamp() - INTERVAL '1 second'
         WHERE tenant_id = $1 AND job_id = $2 AND state = 'running' AND attempt_count = 1",
    )
    .bind(TENANT)
    .bind(job_id)
    .execute(pool)
    .await?;
    assert_eq!(expired.rows_affected(), 1);
    let resumed = request("resumed-ensure")?;
    let SecondaryIndexClaimOutcome::Acquired(lease) = manager.claim(&resumed).await? else {
        panic!("the expired job must be reclaimable after the original DDL session exits");
    };
    assert_eq!(lease.job_id(), job_id);
    assert_eq!(lease.attempt_count(), 2);
    assert!(matches!(
        manager.execute(&lease).await?,
        crate::SecondaryIndexExecutionOutcome::Ready { .. }
    ));
    manager.succeed(&lease).await?;
    test.cleanup().await
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_locale_job_blocks_downgrade_without_weakening_its_constraint() -> TestResult<()> {
    let test = PostgresTestDb::setup().await?;
    let pool = test.db.get_postgres_connection_pool();
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO index_jobs (tenant_id, job_id, kind, scope_kind, module_name, entity_name, schema_version, locale_key, request, retry_epoch, failure_count)
         VALUES ($1, $2, 'rebuild', 'locale', 'catalog', 'product', 1, 'en-US', '{}'::jsonb, 2, 1)"
    ).bind(TENANT).bind(id).execute(pool).await?;
    let manager = SchemaManager::new(&test.db);
    let migrations = IndexModule.migrations();
    let locale_scope = migrations
        .last()
        .expect("the locale-scope migration is registered");
    assert_eq!(
        locale_scope.name(),
        "m20260808_000009_add_index_job_locale_scope"
    );
    assert!(locale_scope.down(&manager).await.is_err());
    let saved: (String, i32, i32) = sqlx::query_as(
        "SELECT locale_key, retry_epoch, failure_count FROM index_jobs WHERE tenant_id = $1 AND job_id = $2"
    ).bind(TENANT).bind(id).fetch_one(pool).await?;
    assert_eq!(saved, ("en-US".into(), 2, 1));
    // Locale key must remain mandatory for a locale-scoped job after the failed transition.
    assert!(
        sqlx::query("UPDATE index_jobs SET locale_key = NULL WHERE tenant_id = $1 AND job_id = $2")
            .bind(TENANT)
            .bind(id)
            .execute(pool)
            .await
            .is_err()
    );
    test.cleanup().await
}

struct EmptySource;

#[async_trait::async_trait]
impl crate::IndexSource for EmptySource {
    async fn scan(
        &self,
        request: crate::IndexSourceScanRequest,
    ) -> Result<crate::IndexSourcePage, crate::IndexSourceFailure> {
        Ok(crate::IndexSourcePage::new(&request, vec![], None).unwrap())
    }

    async fn load(
        &self,
        request: crate::IndexSourceLoadRequest,
    ) -> Result<crate::IndexSourceLoadBatch, crate::IndexSourceFailure> {
        Ok(crate::IndexSourceLoadBatch::new(&request, vec![]).unwrap())
    }
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_concurrent_reconciliation_requeue_keeps_generation_and_one_immutable_audit()
-> TestResult<()> {
    use super::super::source_job_recovery::PostgresIndexJobRecoveryStore;
    use crate::{
        INDEX_RECONCILIATION_WORKER, IndexReconciliationSchedulerPolicy,
        PostgresIndexReconciliationWorkAdapter,
    };
    use crate::{
        IndexJobRequeueOutcome, IndexJobRequeueRequest, materialize_index_schema_registry,
        materialize_index_source_registry, register_index_schema_source, register_index_source,
    };
    use rustok_runtime::{ModuleWorkHandler, ModuleWorkOutcome, ModuleWorkSource};
    let test = PostgresTestDb::setup().await?;
    let mut schema = Fixture::new()
        .schemas
        .into_iter()
        .find(|schema| schema.reference == schema_ref("product"))
        .unwrap();
    schema.links.clear();
    let mut extensions = rustok_core::ModuleRuntimeExtensions::default();
    let source = "catalog-product-hardening";
    register_index_schema_source(&mut extensions, "catalog", schema.clone())?;
    register_index_source(
        &mut extensions,
        "catalog",
        source,
        [schema.reference.clone()],
        EmptySource,
    )?;
    let schemas = materialize_index_schema_registry(&extensions)?.unwrap();
    let sources = materialize_index_source_registry(&extensions)?.unwrap();
    PostgresSchemaRegistrationStore::new(test.db.clone())
        .register(TENANT, &schema)
        .await?;
    let job = Uuid::new_v4();
    let request =
        json!({"contract":"index_reconciliation_job_v1","source_name":source,"pass_count":2});
    let pool = test.db.get_postgres_connection_pool();
    sqlx::query("INSERT INTO index_jobs (tenant_id, job_id, kind, state, scope_kind, module_name, entity_name,
        schema_version, request, cursor, attempt_count, failure_count, retry_epoch, completed_at)
        VALUES ($1,$2,'reconcile','failed','schema','catalog','product',1,$3,'{}'::jsonb,5,3,2,CURRENT_TIMESTAMP)")
        .bind(TENANT).bind(job).bind(&request).execute(pool).await?;
    let store = PostgresIndexJobRecoveryStore::new(test.db.clone());
    let attempt = |actor| IndexJobRequeueRequest::new(TENANT, job, actor, "Owner repaired");
    let invocation = attempt(Uuid::new_v4())?;
    assert_eq!(
        store
            .requeue_replay(invocation.clone(), &sources, schemas.registry())
            .await?,
        IndexJobRequeueOutcome::NotFound
    );
    sqlx::query("UPDATE index_schemas SET status='retired'")
        .execute(pool)
        .await?;
    assert_eq!(
        store
            .requeue_reconciliation(invocation.clone(), &sources, schemas.registry())
            .await?,
        IndexJobRequeueOutcome::ScopeUnavailable
    );
    sqlx::query("UPDATE index_schemas SET status='active'")
        .execute(pool)
        .await?;
    let (one, two) = tokio::join!(
        store.requeue_reconciliation(invocation, &sources, schemas.registry()),
        store.requeue_reconciliation(attempt(Uuid::new_v4())?, &sources, schemas.registry())
    );
    let outcomes = [one?, two?];
    assert_eq!(outcomes.iter().filter(|outcome| matches!(outcome, IndexJobRequeueOutcome::Requeued { job_id, retry_epoch: 3, .. } if *job_id == job)).count(), 1);
    assert!(outcomes.contains(&IndexJobRequeueOutcome::NotFailed));
    let row: (String, i32, i32, i32, Value, Value) = sqlx::query_as(
        "SELECT state, attempt_count, failure_count, retry_epoch, request, cursor FROM index_jobs WHERE job_id=$1")
        .bind(job).fetch_one(pool).await?;
    assert_eq!((row.0.as_str(), row.1, row.2, row.3), ("pending", 5, 0, 3));
    assert_eq!(row.4, request);
    assert_eq!(row.5["completed_passes"], json!(0));
    let aud: (String, i64) =
        sqlx::query_as("SELECT MIN(job_kind), COUNT(*) FROM index_job_recovery_audits")
            .fetch_one(pool)
            .await?;
    assert_eq!(aud, ("reconcile".to_owned(), 1));

    // Verify the real Postgres discovery, claim and acknowledgment path after recovery.
    let adapter = PostgresIndexReconciliationWorkAdapter::new(
        test.db.clone(),
        sources,
        schemas.shared(),
        IndexReconciliationSchedulerPolicy::default(),
    );
    let item = adapter.claim(INDEX_RECONCILIATION_WORKER).await?.unwrap();
    assert_eq!(item.id, job);
    assert!(
        adapter
            .complete(&item, ModuleWorkOutcome::Completed)
            .await
            .is_err()
    );
    let result = adapter.execute(item.clone()).await?;
    assert_eq!(result, ModuleWorkOutcome::Completed);
    adapter.complete(&item, result).await?;
    let stale = |field: &str, value: i64| {
        let mut stale = item.clone();
        stale.payload[field] = json!(value);
        stale
    };
    assert!(
        adapter
            .complete(&stale("retry_epoch", 2), ModuleWorkOutcome::Completed)
            .await
            .is_err()
    );
    assert!(
        adapter
            .complete(&stale("lease_generation", 4), ModuleWorkOutcome::Completed)
            .await
            .is_err()
    );
    sqlx::query("UPDATE index_jobs SET cursor = jsonb_set(cursor, '{completed_passes}', '1') WHERE tenant_id = $1 AND job_id = $2")
        .bind(TENANT).bind(job).execute(pool).await?;
    assert!(
        adapter
            .complete(&item, ModuleWorkOutcome::Completed)
            .await
            .is_err()
    );
    for sql in [
        "UPDATE index_job_recovery_audits SET reason='changed'",
        "DELETE FROM index_job_recovery_audits",
        "TRUNCATE index_job_recovery_audits",
    ] {
        assert!(test.db.execute_unprepared(sql).await.is_err());
    }
    test.cleanup().await
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_mutation_and_checkpoint_rollback_if_lease_expires_during_write() -> TestResult<()>
{
    use super::super::mutation_store::JobMutationFence;
    use crate::{
        IndexReplayCheckpoint, IndexReplayCheckpointKey, IndexReplayCheckpointStore,
        IndexReplayJobAcquireOutcome, IndexReplayJobLeaseRequest, MutationStorageError,
        PostgresIndexReplayCheckpointStore, PostgresIndexReplayJobStore,
    };
    let test = PostgresTestDb::setup().await?;
    let fixture = Fixture::new();
    let schema = fixture
        .schemas
        .iter()
        .find(|schema| schema.reference == schema_ref("channel"))
        .unwrap();
    PostgresSchemaRegistrationStore::new(test.db.clone())
        .register(TENANT, schema)
        .await?;
    let jobs = PostgresIndexReplayJobStore::new(test.db.clone());
    let source = "hardening-fence";
    let request = |worker| {
        IndexReplayJobLeaseRequest::new(
            TENANT,
            schema.reference.clone(),
            source,
            worker,
            Duration::from_secs(2),
        )
    };
    // Force a wall-clock expiry AFTER the job row has been locked and the storage write has run.
    // CURRENT_TIMESTAMP would still say the lease is valid at the second guard in this transaction.
    test.db.execute_unprepared("CREATE FUNCTION wait_for_job_expiry() RETURNS trigger AS $$
        BEGIN
            PERFORM pg_sleep_until(lease_expires_at + INTERVAL '20 milliseconds')
              FROM index_jobs WHERE tenant_id=NEW.tenant_id AND kind='rebuild' AND state='running';
            RETURN NEW;
        END; $$ LANGUAGE plpgsql;
        CREATE TRIGGER delay_entity AFTER INSERT ON index_entities FOR EACH ROW EXECUTE FUNCTION wait_for_job_expiry();
        CREATE TRIGGER delay_checkpoint AFTER INSERT ON index_checkpoints FOR EACH ROW EXECUTE FUNCTION wait_for_job_expiry();").await?;
    let IndexReplayJobAcquireOutcome::Acquired(first) = jobs.acquire(&request("first")?).await?
    else {
        panic!("first lease");
    };
    let store = PostgresMutationStore::new(test.db.clone()).with_job_fence(JobMutationFence {
        tenant_id: TENANT,
        job_id: first.job_id(),
        schema: schema.reference.clone(),
        locale: None,
        source_name: source.into(),
        worker_id: first.worker_id().into(),
        attempt_count: first.attempt_count(),
        kind: "rebuild",
    });
    let delivery = MutationDelivery::from_event(
        source,
        IndexMutation::Upsert {
            event_id: Uuid::new_v4(),
            record: channel_record(&schema.reference, Uuid::new_v4(), "expiry"),
        },
    )?;
    assert_eq!(
        store.apply(&fixture.registry, &delivery).await.unwrap_err(),
        MutationStorageError::JobLeaseLost
    );
    let pool = test.db.get_postgres_connection_pool();
    for count_sql in [
        "SELECT COUNT(*) FROM index_entities",
        "SELECT COUNT(*) FROM index_inbox",
    ] {
        let rows: i64 = sqlx::query_scalar(count_sql).fetch_one(pool).await?;
        assert_eq!(rows, 0, "{count_sql}");
    }
    let IndexReplayJobAcquireOutcome::Acquired(second) = jobs.acquire(&request("second")?).await?
    else {
        panic!("second lease");
    };
    assert_eq!(second.job_id(), first.job_id());
    let checkpoint = IndexReplayCheckpoint::new(
        IndexReplayCheckpointKey::new(TENANT, source, schema.reference.clone())?,
        None,
        None,
        None,
    )?;
    let checkpoints = PostgresIndexReplayCheckpointStore::new(test.db.clone(), second);
    assert_eq!(
        checkpoints
            .commit_replay_checkpoint(&checkpoint)
            .await
            .unwrap_err()
            .code(),
        "checkpoint_lease_lost"
    );
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM index_checkpoints")
        .fetch_one(pool)
        .await?;
    assert_eq!(rows, 0);

    let IndexReplayJobAcquireOutcome::Acquired(cancelled) =
        jobs.acquire(&request("third")?).await?
    else {
        panic!("third lease");
    };
    sqlx::query("UPDATE index_jobs SET cancel_requested=TRUE WHERE job_id=$1")
        .bind(cancelled.job_id())
        .execute(pool)
        .await?;
    let checkpoints = PostgresIndexReplayCheckpointStore::new(test.db.clone(), cancelled);
    assert_eq!(
        checkpoints
            .commit_replay_checkpoint(&checkpoint)
            .await
            .unwrap_err()
            .code(),
        "checkpoint_lease_lost"
    );
    test.cleanup().await
}

#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn postgres_waiting_checkpoint_and_heartbeat_cannot_use_an_expired_lease() -> TestResult<()> {
    use crate::{
        IndexReplayCheckpointKey, IndexReplayCheckpointStore, IndexReplayJobAcquireOutcome,
        IndexReplayJobError, IndexReplayJobLeaseRequest, PostgresIndexReplayCheckpointStore,
        PostgresIndexReplayJobStore,
    };
    let test = PostgresTestDb::setup().await?;
    let fixture = Fixture::new();
    let schema = fixture
        .schemas
        .iter()
        .find(|schema| schema.reference == schema_ref("channel"))
        .unwrap();
    PostgresSchemaRegistrationStore::new(test.db.clone())
        .register(TENANT, schema)
        .await?;
    let jobs = PostgresIndexReplayJobStore::new(test.db.clone());
    let pool = test.db.get_postgres_connection_pool();
    let source = "hardening-lock-order";
    let request = IndexReplayJobLeaseRequest::new(
        TENANT,
        schema.reference.clone(),
        source,
        "worker",
        Duration::from_secs(4),
    )?;
    let mut previous = None;
    for heartbeat in [false, true] {
        let IndexReplayJobAcquireOutcome::Acquired(lease) = jobs.acquire(&request).await? else {
            panic!("expected due job");
        };
        if let Some(job_id) = previous {
            assert_eq!(lease.job_id(), job_id);
            assert_eq!(lease.attempt_count(), 2);
        }
        previous = Some(lease.job_id());
        // Take only a row lock, not an UPDATE: PostgreSQL does not need to re-evaluate an
        // earlier scan filter against a newer row version when this transaction releases it.
        let mut blocker = pool.begin().await?;
        let blocker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *blocker)
            .await?;
        sqlx::query(
            "SELECT job_id FROM index_jobs WHERE tenant_id = $1 AND job_id = $2 FOR UPDATE",
        )
        .bind(TENANT)
        .bind(lease.job_id())
        .fetch_one(&mut *blocker)
        .await?;
        let waiter_lease = lease.clone();
        let waiter_db = test.db.clone();
        let checkpoint = IndexReplayCheckpointKey::new(TENANT, source, schema.reference.clone())?;
        let waiter = tokio::spawn(async move {
            if heartbeat {
                let result = PostgresIndexReplayJobStore::new(waiter_db)
                    .heartbeat(&waiter_lease, Duration::from_secs(60))
                    .await;
                assert!(
                    matches!(result, Err(IndexReplayJobError::LeaseLost)),
                    "{result:?}"
                );
            } else {
                let result = PostgresIndexReplayCheckpointStore::new(waiter_db, waiter_lease)
                    .load_replay_checkpoint(&checkpoint)
                    .await;
                assert_eq!(result.unwrap_err().code(), "checkpoint_lease_lost");
            }
        });
        // Prove the query was waiting while the lease was still valid, then cross the actual
        // persisted expiry before releasing the lock. Sleeping on the application clock alone
        // could let the old SQL start after expiry and make this regression pass incorrectly.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let waiting: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)))",
                )
                .bind(blocker_pid)
                .fetch_one(pool)
                .await?;
                if waiting {
                    break Ok::<(), sqlx::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await??;
        let active: bool = sqlx::query_scalar(
            "SELECT lease_expires_at > clock_timestamp() FROM index_jobs WHERE tenant_id = $1 AND job_id = $2",
        )
        .bind(TENANT)
        .bind(lease.job_id())
        .fetch_one(&mut *blocker)
        .await?;
        assert!(active, "waiter must be blocked before expiry");
        sqlx::query("SELECT pg_sleep_until(lease_expires_at + INTERVAL '20 milliseconds') FROM index_jobs WHERE tenant_id = $1 AND job_id = $2")
            .bind(TENANT)
            .bind(lease.job_id())
            .execute(&mut *blocker)
            .await?;
        blocker.commit().await?;
        tokio::time::timeout(Duration::from_secs(5), waiter).await??;
        let expired: bool = sqlx::query_scalar(
            "SELECT lease_expires_at <= clock_timestamp() FROM index_jobs WHERE tenant_id = $1 AND job_id = $2",
        )
        .bind(TENANT)
        .bind(lease.job_id())
        .fetch_one(pool)
        .await?;
        assert!(expired, "an expired generation must stay expired");
    }
    test.cleanup().await
}
