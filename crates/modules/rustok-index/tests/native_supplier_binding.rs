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
