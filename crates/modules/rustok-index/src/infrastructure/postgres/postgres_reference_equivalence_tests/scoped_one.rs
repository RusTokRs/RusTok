use rust_decimal::Decimal;

use super::*;

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; included in the broad M8 runner"]
async fn postgres_scoped_price_ceiling_stays_on_the_matching_variant() -> TestResult<()> {
    let db = PostgresTestDb::setup().await?;
    let result = exercise(&db).await;
    let cleanup = db.cleanup().await;
    result?;
    cleanup
}

async fn exercise(db: &PostgresTestDb) -> TestResult<()> {
    let mut fixture = Fixture::new();
    let variant = schema_ref("variant");
    let price = schema_ref("price");
    fixture.schemas.push(IndexSchema {
        reference: price.clone(),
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
                "amount",
                IndexValueType::Decimal,
                FieldCardinality::One,
                true,
                true,
            ),
        ],
        links: Vec::new(),
    });
    fixture
        .schemas
        .iter_mut()
        .find(|schema| schema.reference == variant)
        .ok_or("missing Variant schema")?
        .links
        .push(IndexLink {
            name: link("price"),
            source_fields: vec![field_name("id")],
            target_schema: price.clone(),
            target_fields: vec![field_name("id")],
            cardinality: LinkCardinality::One,
        });
    for (child, cents) in [(11, 2100), (12, 100), (13, 1001), (14, 1201)] {
        let id = Uuid::from_u128(child + 200);
        let child = fixture
            .records
            .iter_mut()
            .find(|row| row.key.entity_id == Uuid::from_u128(child))
            .ok_or("missing Variant record")?;
        child.links.push(IndexLinkValue {
            name: link("price"),
            targets: vec![LinkedEntityKey {
                schema: price.clone(),
                entity_id: id,
                locale: None,
            }],
        });
        fixture.records.push(IndexRecord {
            key: EntityKey {
                tenant_id: TENANT,
                schema: price.clone(),
                entity_id: id,
                locale: None,
            },
            source_version: 1,
            fields: BTreeMap::from([
                (field_name("id"), IndexValue::Uuid(id)),
                (
                    field_name("amount"),
                    IndexValue::Decimal(Decimal::new(cents, 2)),
                ),
            ]),
            links: Vec::new(),
        });
    }
    let mut registry = SchemaRegistry::new();
    registry.register_batch(fixture.schemas.clone())?;
    fixture.registry = Arc::new(registry);
    let registration = PostgresSchemaRegistrationStore::new(db.db.clone());
    for schema in &fixture.schemas {
        registration.register(TENANT, schema).await?;
    }
    let store = PostgresMutationStore::new(db.db.clone());
    for row in &fixture.records {
        store
            .apply(
                &fixture.registry,
                &MutationDelivery::from_event(
                    "m8-scoped-one-equivalence",
                    IndexMutation::Upsert {
                        event_id: Uuid::new_v4(),
                        record: row.clone(),
                    },
                )?,
            )
            .await?;
    }
    let port = PostgresIndexQueryPort::new(db.db.clone(), Arc::clone(&fixture.registry));
    let reference = ReferenceFixture::new(&fixture.registry, &fixture.records);
    let scope = |predicate| FilterExpr::AnyLinked {
        link: link("variants"),
        predicate: Box::new(predicate),
    };
    let amount = linked_path(&["variants", "price"], "amount");
    let ceiling = FilterExpr::Lte(amount.clone(), IndexValue::Decimal(Decimal::new(1201, 2)));
    let score = FilterExpr::Gte(linked_path(&["variants"], "score"), IndexValue::Integer(7));
    let mut capped = query(
        vec![root_path("id")],
        Some(scope(FilterExpr::And(vec![score.clone(), ceiling.clone()]))),
        vec![OrderExpr {
            field: amount.clone(),
            direction: OrderDirection::MinAsc,
        }],
    );
    capped.pagination = Pagination::Cursor {
        first: 1,
        after: None,
    };
    let first = assert_equivalent(&port, &reference, capped.clone()).await?;
    assert_eq!(first.items[0].entity_id, Uuid::from_u128(102));
    assert_eq!(first.exact_count, Some(2));
    let token = first
        .next_cursor
        .ok_or("missing exact Decimal continuation")?;
    assert_eq!(
        crate::CursorCodec::decode_scoped_for_query(&token, &capped, &fixture.registry)?
            .order_values,
        [IndexValue::Decimal(Decimal::new(1001, 2))],
    );
    let localized = crate::LocalizedEntityQuery::new(capped.clone(), None, None);
    let page = port.execute_localized_query(localized).await?;
    assert_eq!(page.items[0].entity_id, Uuid::from_u128(102));
    assert_eq!(page.exact_count, Some(2));
    capped.pagination = Pagination::Cursor {
        first: 1,
        after: Some(token),
    };
    let second = assert_equivalent(&port, &reference, capped.clone()).await?;
    assert_eq!(second.items[0].entity_id, Uuid::from_u128(103));
    assert_eq!(second.exact_count, Some(2));
    assert!(!second.has_more);
    // Product 101's cheap sibling cannot satisfy the scored Variant's range.
    let excluded = query(
        vec![root_path("id")],
        Some(scope(FilterExpr::And(vec![
            score,
            FilterExpr::Not(Box::new(ceiling)),
        ]))),
        Vec::new(),
    );
    let inverse = assert_equivalent(&port, &reference, excluded).await?;
    assert_eq!(inverse.items[0].entity_id, Uuid::from_u128(101));
    assert_eq!(inverse.exact_count, Some(1));

    let price_id = Uuid::from_u128(214);
    let removed = fixture
        .records
        .iter()
        .find(|row| row.key.entity_id == price_id)
        .ok_or("missing price for tombstone")?;
    store
        .apply(
            &fixture.registry,
            &MutationDelivery::from_event(
                "m8-scoped-one-equivalence",
                IndexMutation::Delete {
                    event_id: Uuid::new_v4(),
                    key: removed.key.clone(),
                    source_version: 2,
                },
            )?,
        )
        .await?;
    let remaining = fixture
        .records
        .iter()
        .filter(|row| row.key != removed.key)
        .cloned()
        .collect::<Vec<_>>();
    let reference = ReferenceFixture::new(&fixture.registry, &remaining);
    capped.pagination = Pagination::Cursor {
        first: 10,
        after: None,
    };
    let page = assert_equivalent(&port, &reference, capped.clone()).await?;
    assert_eq!(page.exact_count, Some(1));
    assert_eq!(page.items[0].entity_id, Uuid::from_u128(102));
    let no_amount = query(
        vec![root_path("id")],
        Some(scope(FilterExpr::IsNull(amount, true))),
        Vec::new(),
    );
    let missing = assert_equivalent(&port, &reference, no_amount).await?;
    assert_eq!(missing.items[0].entity_id, Uuid::from_u128(103));
    assert_eq!(missing.exact_count, Some(1));
    Ok(())
}
