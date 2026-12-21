//! Test supplier. This crate owns its fixture data but never registers itself
//! with a host or imports the Index runtime.
use std::collections::BTreeMap;

use async_trait::async_trait;
use rustok_index_ports::{
    EntityKey, EntityName, FieldCardinality, FieldName, IndexField, IndexLink, IndexLinkValue,
    IndexMutation, IndexRecord, IndexSchema, IndexSource, IndexSourceFailure, IndexSourceLoadBatch,
    IndexSourceLoadRequest, IndexSourcePage, IndexSourceScanRequest, IndexValue, IndexValueType,
    LinkCardinality, LinkName, LinkedEntityKey, LocaleMode, ModuleName, SchemaRef, SchemaVersion,
    derive_index_schema_source_event_id,
};
use uuid::Uuid;

pub const OWNER: &str = "example-supplier";

fn schema_ref(entity: &str) -> SchemaRef {
    SchemaRef {
        module: ModuleName::new(OWNER).unwrap(),
        entity: EntityName::new(entity).unwrap(),
        version: SchemaVersion::INITIAL,
    }
}

fn field(name: &str, value_type: IndexValueType, queryable: bool) -> IndexField {
    IndexField {
        name: FieldName::new(name).unwrap(),
        value_type,
        cardinality: FieldCardinality::One,
        nullable: false,
        selectable: queryable,
        filterable: queryable,
        sortable: queryable,
    }
}

pub fn schemas() -> [IndexSchema; 2] {
    [
        IndexSchema {
            reference: schema_ref("offer"),
            locale_mode: LocaleMode::None,
            fields: vec![
                field("dispatch_minutes", IndexValueType::Integer, true),
                field("dispatch_profile_id", IndexValueType::Uuid, false),
            ],
            links: vec![IndexLink {
                name: LinkName::new("dispatch_profile").unwrap(),
                source_fields: vec![FieldName::new("dispatch_profile_id").unwrap()],
                target_schema: schema_ref("dispatch-profile"),
                target_fields: vec![FieldName::new("id").unwrap()],
                cardinality: LinkCardinality::One,
            }],
        },
        IndexSchema {
            reference: schema_ref("dispatch-profile"),
            locale_mode: LocaleMode::None,
            fields: vec![field("id", IndexValueType::Uuid, true)],
            links: vec![],
        },
    ]
}

pub struct Supplier([IndexMutation; 2]);

impl Supplier {
    pub fn new(tenant_id: Uuid) -> Self {
        let offer = Uuid::from_u128(1);
        let profile = Uuid::from_u128(2);
        let record = |entity: &str, entity_id, fields, links| IndexRecord {
            key: EntityKey {
                tenant_id,
                schema: schema_ref(entity),
                entity_id,
                locale: None,
            },
            source_version: 1,
            fields,
            links,
        };
        let delivery = |record: IndexRecord| IndexMutation::Upsert {
            event_id: derive_index_schema_source_event_id(
                OWNER,
                record.key.tenant_id,
                &record.key.schema,
                record.key.entity_id,
                record.key.locale.as_ref(),
                record.source_version,
            )
            .expect("fixture identifiers are valid"),
            record,
        };
        Self([
            delivery(record(
                "offer",
                offer,
                BTreeMap::from([
                    (
                        FieldName::new("dispatch_minutes").unwrap(),
                        IndexValue::Integer(25),
                    ),
                    (
                        FieldName::new("dispatch_profile_id").unwrap(),
                        IndexValue::Uuid(profile),
                    ),
                ]),
                vec![IndexLinkValue {
                    name: LinkName::new("dispatch_profile").unwrap(),
                    targets: vec![LinkedEntityKey {
                        schema: schema_ref("dispatch-profile"),
                        entity_id: profile,
                        locale: None,
                    }],
                }],
            )),
            delivery(record(
                "dispatch-profile",
                profile,
                BTreeMap::from([(FieldName::new("id").unwrap(), IndexValue::Uuid(profile))]),
                vec![],
            )),
        ])
    }
}

#[async_trait]
impl IndexSource for Supplier {
    async fn scan(
        &self,
        request: IndexSourceScanRequest,
    ) -> Result<IndexSourcePage, IndexSourceFailure> {
        if request.cursor().is_some() || request.locale().is_some() {
            return Err(IndexSourceFailure::permanent("unsupported_scan_scope").unwrap());
        }
        let rows = self
            .0
            .iter()
            .filter(|row| {
                row.key().tenant_id == request.tenant_id() && &row.key().schema == request.schema()
            })
            .cloned()
            .collect();
        IndexSourcePage::new(&request, rows, None)
            .map_err(|_| IndexSourceFailure::permanent_internal_error())
    }

    async fn load(
        &self,
        request: IndexSourceLoadRequest,
    ) -> Result<IndexSourceLoadBatch, IndexSourceFailure> {
        let rows = self
            .0
            .iter()
            .filter(|row| request.keys().contains(row.key()))
            .cloned()
            .collect();
        IndexSourceLoadBatch::new(&request, rows)
            .map_err(|_| IndexSourceFailure::permanent_internal_error())
    }
}

#[cfg(test)]
mod tests {
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    use super::*;
    use rustok_index_ports::LocaleKey;

    // This immutable fixture has no async I/O and must complete immediately.
    fn ready<T>(future: impl Future<Output = T>) -> T {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("fixture unexpectedly needs a runtime"),
        }
    }

    #[test]
    fn replay_returns_the_declared_field_and_exact_relation() {
        let [offer, profile] = schemas();
        offer.validate().unwrap();
        profile.validate().unwrap();
        assert_eq!(offer.links[0].target_schema, profile.reference);
        assert!(
            offer
                .fields
                .iter()
                .any(|field| field.name.as_str() == "dispatch_profile_id"
                    && !field.selectable
                    && !field.filterable
                    && !field.sortable)
        );

        let tenant = Uuid::from_u128(10);
        let supplier = Supplier::new(tenant);
        let read = |schema| {
            ready(supplier.scan(IndexSourceScanRequest::new(tenant, schema, None, 1).unwrap()))
                .unwrap()
        };
        let offers = read(offer.reference);
        assert!(offers.is_complete());
        let [IndexMutation::Upsert { record, .. }] = offers.mutations() else {
            panic!("one offer")
        };
        assert_eq!(
            record.fields[&FieldName::new("dispatch_minutes").unwrap()],
            IndexValue::Integer(25)
        );
        let profiles = read(profile.reference);
        let [target] = profiles.mutations() else {
            panic!("one profile")
        };
        assert_eq!(record.links[0].targets[0].entity_id, target.key().entity_id);
        assert_eq!(record.links[0].targets[0].schema, target.key().schema);
        assert_eq!(
            ready(supplier.load(IndexSourceLoadRequest::new(vec![record.key.clone()]).unwrap()))
                .unwrap()
                .mutations(),
            offers.mutations()
        );
    }

    #[test]
    fn foreign_tenant_and_wrong_locale_do_not_get_a_copy() {
        let tenant = Uuid::from_u128(10);
        let foreign = Uuid::from_u128(20);
        let [offer, _] = schemas();
        let supplier = Supplier::new(tenant);
        let request =
            IndexSourceScanRequest::new(foreign, offer.reference.clone(), None, 5).unwrap();
        assert!(
            ready(supplier.scan(request))
                .unwrap()
                .mutations()
                .is_empty()
        );
        let request = IndexSourceLoadRequest::new(vec![EntityKey {
            tenant_id: foreign,
            schema: offer.reference.clone(),
            entity_id: Uuid::from_u128(1),
            locale: None,
        }])
        .unwrap();
        assert!(
            ready(supplier.load(request))
                .unwrap()
                .mutations()
                .is_empty()
        );
        let wrong_locale = IndexSourceScanRequest::for_locale(
            tenant,
            offer.reference,
            LocaleKey::new("en").unwrap(),
            None,
            5,
        )
        .unwrap();
        let error = ready(supplier.scan(wrong_locale)).unwrap_err();
        assert_eq!(error.code(), "unsupported_scan_scope");
        assert!(!error.is_retryable());
    }
}
