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
