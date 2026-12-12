use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashSet},
};

use thiserror::Error;
use uuid::Uuid;

use crate::domain::{
    EntityKey, FieldPath, FilterExpr, IndexMutation, IndexQuery, IndexRecord, IndexValue,
    LocaleMode, OrderDirection, Pagination,
};

use super::{
    CursorCodec, CursorValidationError, IndexCursor, QueryValidationError, RecordValidationError,
    SchemaRegistry, SchemaRegistryError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApplyOutcome {
    Applied,
    DuplicateEvent,
    StaleIgnored,
}

#[derive(Debug, Error)]
enum ReferenceQueryError {
    #[error(transparent)]
    Validation(#[from] QueryValidationError),
    #[error(transparent)]
    Cursor(#[from] CursorValidationError),
}

struct ReferenceIndex<'a> {
    registry: &'a SchemaRegistry,
    records: BTreeMap<EntityKey, IndexRecord>,
    tombstones: BTreeMap<EntityKey, u64>,
    events: HashSet<Uuid>,
}

impl<'a> ReferenceIndex<'a> {
    fn new(registry: &'a SchemaRegistry) -> Self {
        Self {
            registry,
            records: BTreeMap::new(),
            tombstones: BTreeMap::new(),
            events: HashSet::new(),
        }
    }

    fn apply(&mut self, mutation: IndexMutation) -> Result<ApplyOutcome, RecordValidationError> {
        if self.events.contains(&mutation.event_id()) {
            return Ok(ApplyOutcome::DuplicateEvent);
        }

        self.registry.validate_mutation(&mutation)?;

        self.events.insert(mutation.event_id());
        let key = mutation.key().clone();
        let incoming_version = mutation.source_version();
        let current_version = self
            .records
            .get(&key)
            .map(|record| record.source_version)
            .into_iter()
            .chain(self.tombstones.get(&key).copied())
            .max()
            .unwrap_or(0);

        if incoming_version <= current_version {
            return Ok(ApplyOutcome::StaleIgnored);
        }

        match mutation {
            IndexMutation::Upsert { record, .. } => {
                self.tombstones.remove(&record.key);
                self.records.insert(record.key.clone(), record);
            }
            IndexMutation::Delete {
                key,
                source_version,
                ..
            } => {
                self.records.remove(&key);
                self.tombstones.insert(key, source_version);
            }
        }

        Ok(ApplyOutcome::Applied)
    }

    fn query<'b>(
        &'b self,
        query: &IndexQuery,
    ) -> Result<Vec<&'b IndexRecord>, ReferenceQueryError> {
        self.registry.validate_query(query)?;

        let cursor = match &query.pagination {
            Pagination::Cursor {
                after: Some(encoded),
                ..
            } => Some(CursorCodec::decode_for_query(
                encoded,
                query,
                self.registry,
            )?),
            _ => None,
        };

        let mut records = self
            .records
            .values()
            .filter(|record| record.key.schema == query.schema)
            .filter(|record| record.key.tenant_id == query.scope.tenant_id)
            .filter(|record| record.key.locale == query.scope.locale)
            .filter(|record| {
                query
                    .filter
                    .as_ref()
                    .is_none_or(|filter| self.matches_filter(record, filter))
            })
            .collect::<Vec<_>>();

        records.sort_by(|left, right| self.compare_records(left, right, query));

        if let Some(cursor) = &cursor {
            records.retain(|record| self.compare_record_to_cursor(record, cursor, query).is_gt());
        }

        records = match &query.pagination {
            Pagination::Cursor { first, .. } => records.into_iter().take(*first as usize).collect(),
            Pagination::Offset { limit, offset } => records
                .into_iter()
                .skip(*offset as usize)
                .take(*limit as usize)
                .collect(),
        };

        Ok(records)
    }

    fn cursor_for(
        &self,
        record: &IndexRecord,
        query: &IndexQuery,
    ) -> Result<IndexCursor, QueryValidationError> {
        self.registry.validate_query(query)?;
        let schema = self
            .registry
            .get(&query.schema)
            .ok_or_else(|| SchemaRegistryError::SchemaNotFound(query.schema.clone()))?;
        let order_values = query
            .order_by
            .iter()
            .map(|order| {
                self.values_for_path(record, &order.field)
                    .into_iter()
                    .next()
                    .cloned()
                    .unwrap_or(IndexValue::Null)
            })
            .collect();

        Ok(IndexCursor {
            tenant_id: query.scope.tenant_id,
            schema: query.schema.clone(),
            schema_fingerprint: schema.fingerprint,
            locale: query.scope.locale.clone(),
            order_values,
            entity_id: record.key.entity_id,
        })
    }

    fn compare_records(
        &self,
        left: &IndexRecord,
        right: &IndexRecord,
        query: &IndexQuery,
    ) -> Ordering {
        for order in &query.order_by {
            let comparison = compare_optional_values(
                self.values_for_path(left, &order.field).into_iter().next(),
                self.values_for_path(right, &order.field).into_iter().next(),
            );
            if comparison != Ordering::Equal {
                return apply_direction(comparison, order.direction);
            }
        }
        left.key.entity_id.cmp(&right.key.entity_id)
    }

    fn compare_record_to_cursor(
        &self,
        record: &IndexRecord,
        cursor: &IndexCursor,
        query: &IndexQuery,
    ) -> Ordering {
        for (order, cursor_value) in query.order_by.iter().zip(&cursor.order_values) {
            let record_value = self
                .values_for_path(record, &order.field)
                .into_iter()
                .next();
            let comparison = compare_optional_values(record_value, Some(cursor_value));
            if comparison != Ordering::Equal {
                return apply_direction(comparison, order.direction);
            }
        }
        record.key.entity_id.cmp(&cursor.entity_id)
    }

    fn matches_filter(&self, record: &IndexRecord, filter: &FilterExpr) -> bool {
        self.matches_filter_on(record, filter, 0)
    }

    fn matches_filter_on(
        &self,
        record: &IndexRecord,
        filter: &FilterExpr,
        scope_depth: usize,
    ) -> bool {
        let values =
            |path: &FieldPath| self.values_from(record, &path.links()[scope_depth..], path.field());
        match filter {
            FilterExpr::AnyLinked { link, predicate } => self
                .linked_records(record, link)
                .any(|target| self.matches_filter_on(target, predicate, scope_depth + 1)),
            FilterExpr::And(filters) => filters
                .iter()
                .all(|filter| self.matches_filter_on(record, filter, scope_depth)),
            FilterExpr::Or(filters) => filters
                .iter()
                .any(|filter| self.matches_filter_on(record, filter, scope_depth)),
            FilterExpr::Not(filter) => !self.matches_filter_on(record, filter, scope_depth),
            FilterExpr::Eq(path, expected) => {
                values(path).into_iter().any(|value| value == expected)
            }
            FilterExpr::Ne(path, expected) => {
                let values = values(path);
                !values.is_empty()
                    && values
                        .into_iter()
                        .all(|value| !matches!(value, IndexValue::Null) && value != expected)
            }
            FilterExpr::In(path, expected) => values(path)
                .into_iter()
                .any(|value| expected.contains(value)),
            FilterExpr::Gt(path, expected) => {
                Self::matches_ordered(values(path), expected, Ordering::is_gt)
            }
            FilterExpr::Gte(path, expected) => {
                Self::matches_ordered(values(path), expected, |ordering| {
                    ordering.is_gt() || ordering.is_eq()
                })
            }
            FilterExpr::Lt(path, expected) => {
                Self::matches_ordered(values(path), expected, Ordering::is_lt)
            }
            FilterExpr::Lte(path, expected) => {
                Self::matches_ordered(values(path), expected, |ordering| {
                    ordering.is_lt() || ordering.is_eq()
                })
            }
            FilterExpr::Contains(path, expected) => {
                values(path).into_iter().any(|value| match value {
                    IndexValue::List(values) => values.contains(expected),
                    _ => false,
                })
            }
            FilterExpr::IsNull(path, expected_null) => {
                let values = values(path);
                let is_null = values.is_empty()
                    || values
                        .into_iter()
                        .all(|value| matches!(value, IndexValue::Null));
                is_null == *expected_null
            }
            FilterExpr::TextLike(path, pattern) => {
                values(path).into_iter().any(|value| match value {
                    IndexValue::String(value) => text_like_matches(value, pattern),
                    _ => false,
                })
            }
        }
    }

    fn matches_ordered(
        values: Vec<&IndexValue>,
        expected: &IndexValue,
        predicate: impl Fn(Ordering) -> bool,
    ) -> bool {
        values
            .into_iter()
            .filter_map(|value| compare_values(value, expected))
            .any(predicate)
    }

    fn values_for_path<'b>(
        &'b self,
        record: &'b IndexRecord,
        path: &FieldPath,
    ) -> Vec<&'b IndexValue> {
        self.values_from(record, path.links(), path.field())
    }

    fn values_from<'b>(
        &'b self,
        record: &'b IndexRecord,
        links: &[crate::domain::LinkName],
        field: &crate::domain::FieldName,
    ) -> Vec<&'b IndexValue> {
        let mut current = vec![record];

        for link_name in links {
            current = current
                .into_iter()
                .flat_map(|record| self.linked_records(record, link_name))
                .collect();
        }

        current
            .into_iter()
            .filter_map(|record| record.fields.get(field))
            .collect()
    }
    fn linked_records<'b>(
        &'b self,
        record: &'b IndexRecord,
        name: &crate::domain::LinkName,
    ) -> impl Iterator<Item = &'b IndexRecord> + 'b {
        record
            .links
            .iter()
            .find(|link| link.name == *name)
            .into_iter()
            .flat_map(|link| &link.targets)
            .filter_map(|target| {
                let key = EntityKey {
                    tenant_id: record.key.tenant_id,
                    schema: target.schema.clone(),
                    entity_id: target.entity_id,
                    locale: target.locale.clone(),
                };
                self.records.get(&key)
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextLikeToken {
    AnyMany,
    AnyOne,
    Literal(char),
}

fn text_like_matches(value: &str, pattern: &str) -> bool {
    let mut tokens = Vec::new();
    let mut characters = pattern.chars();
    while let Some(character) = characters.next() {
        match character {
            '%' => tokens.push(TextLikeToken::AnyMany),
            '_' => tokens.push(TextLikeToken::AnyOne),
            '\\' => {
                let Some(literal) = characters.next() else {
                    return false;
                };
                tokens.push(TextLikeToken::Literal(literal));
            }
            literal => tokens.push(TextLikeToken::Literal(literal)),
        }
    }

    let value = value.chars().collect::<Vec<_>>();
    let mut previous = vec![false; value.len() + 1];
    previous[0] = true;

    for token in tokens {
        let mut current = vec![false; value.len() + 1];
        match token {
            TextLikeToken::AnyMany => {
                current[0] = previous[0];
                for index in 1..=value.len() {
                    current[index] = previous[index] || current[index - 1];
                }
            }
            TextLikeToken::AnyOne => {
                current[1..=value.len()].copy_from_slice(&previous[..value.len()]);
            }
            TextLikeToken::Literal(expected) => {
                for index in 1..=value.len() {
                    current[index] = previous[index - 1] && value[index - 1] == expected;
                }
            }
        }
        previous = current;
    }

    previous[value.len()]
}

fn apply_direction(ordering: Ordering, direction: OrderDirection) -> Ordering {
    // INVARIANT: base_direction returns a physical direction
    match direction.base_direction() {
        OrderDirection::Asc => ordering,
        OrderDirection::Desc => ordering.reverse(),
        _ => ordering,
    }
}

// Explicit null and an absent value (for example, a missing linked row) have the
// same key. Reversing this comparison gives DESC NULLS FIRST.
fn compare_optional_values(left: Option<&IndexValue>, right: Option<&IndexValue>) -> Ordering {
    match (left, right) {
        (None | Some(IndexValue::Null), None | Some(IndexValue::Null)) => Ordering::Equal,
        (None | Some(IndexValue::Null), _) => Ordering::Greater,
        (_, None | Some(IndexValue::Null)) => Ordering::Less,
        (Some(left), Some(right)) => compare_values(left, right).unwrap_or(Ordering::Equal),
    }
}

fn compare_values(left: &IndexValue, right: &IndexValue) -> Option<Ordering> {
    match (left, right) {
        (IndexValue::Boolean(left), IndexValue::Boolean(right)) => Some(left.cmp(right)),
        (IndexValue::Integer(left), IndexValue::Integer(right)) => Some(left.cmp(right)),
        (IndexValue::Decimal(left), IndexValue::Decimal(right)) => Some(left.cmp(right)),
        (IndexValue::String(left), IndexValue::String(right)) => Some(left.cmp(right)),
        (IndexValue::Uuid(left), IndexValue::Uuid(right)) => Some(left.cmp(right)),
        (IndexValue::Timestamp(left), IndexValue::Timestamp(right)) => Some(left.cmp(right)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use proptest::prelude::*;

    use super::*;
    use crate::domain::{
        EntityName, FieldCardinality, FieldName, IndexField, IndexQueryScope, IndexSchema,
        IndexValueType, LocaleKey, ModuleName, OrderExpr, SchemaRef, SchemaVersion,
    };

    fn schema_ref() -> SchemaRef {
        SchemaRef {
            module: ModuleName::new("test").unwrap(),
            entity: EntityName::new("item").unwrap(),
            version: SchemaVersion::INITIAL,
        }
    }

    fn registry() -> SchemaRegistry {
        let schema = IndexSchema {
            reference: schema_ref(),
            locale_mode: LocaleMode::Required,
            fields: vec![IndexField {
                name: FieldName::new("value").unwrap(),
                value_type: IndexValueType::Integer,
                cardinality: FieldCardinality::One,
                nullable: false,
                selectable: true,
                filterable: true,
                sortable: true,
            }],
            links: Vec::new(),
        };
        let mut registry = SchemaRegistry::new();
        registry.register(schema).unwrap();
        registry
    }

    fn record(tenant: Uuid, entity: Uuid, version: u64, value: i64) -> IndexRecord {
        IndexRecord {
            key: EntityKey {
                tenant_id: tenant,
                schema: schema_ref(),
                entity_id: entity,
                locale: Some(LocaleKey::new("en-US").unwrap()),
            },
            source_version: version,
            fields: BTreeMap::from([(
                FieldName::new("value").unwrap(),
                IndexValue::Integer(value),
            )]),
            links: Vec::new(),
        }
    }

    fn query(tenant_id: Uuid) -> IndexQuery {
        IndexQuery {
            scope: IndexQueryScope {
                tenant_id,
                locale: Some(LocaleKey::new("en-US").unwrap()),
            },
            schema: schema_ref(),
            fields: vec![FieldPath::new(FieldName::new("value").unwrap())],
            filter: Some(FilterExpr::Gte(
                FieldPath::new(FieldName::new("value").unwrap()),
                IndexValue::Integer(2),
            )),
            order_by: vec![OrderExpr {
                field: FieldPath::new(FieldName::new("value").unwrap()),
                direction: OrderDirection::Asc,
            }],
            pagination: Pagination::Cursor {
                first: 10,
                after: None,
            },
            include_exact_count: true,
        }
    }

    #[test]
    fn scoped_filter_binds_conditions_to_one_live_child() {
        use crate::domain::{
            IndexLink, IndexLinkValue, LinkCardinality, LinkName, LinkedEntityKey,
        };
        let root_schema = schema_ref();
        let base = registry();
        let mut root = base.get(&root_schema).unwrap().schema.clone();
        let mut target = root.clone();
        target.reference.entity = EntityName::new("child").unwrap();
        let name = LinkName::new("children").unwrap();
        let field = FieldName::new("value").unwrap();
        root.links.push(IndexLink {
            name: name.clone(),
            target_schema: target.reference.clone(),
            source_fields: vec![field.clone()],
            target_fields: vec![field.clone()],
            cardinality: LinkCardinality::Many,
        });
        let mut registry = SchemaRegistry::new();
        registry.register_batch(vec![root, target.clone()]).unwrap();
        let tenant = Uuid::from_u128(1);
        let mut index = ReferenceIndex::new(&registry);
        let mut parent = record(tenant, Uuid::from_u128(10), 1, 0);
        let mut targets = Vec::new();
        for (id, value) in [(11, 1), (12, 3)] {
            let mut child = record(tenant, Uuid::from_u128(id), 1, value);
            child.key.schema = target.reference.clone();
            targets.push(LinkedEntityKey {
                schema: child.key.schema.clone(),
                entity_id: child.key.entity_id,
                locale: child.key.locale.clone(),
            });
            index
                .apply(IndexMutation::Upsert {
                    event_id: Uuid::new_v4(),
                    record: child,
                })
                .unwrap();
        }
        parent.links.push(IndexLinkValue {
            name: name.clone(),
            targets,
        });
        index
            .apply(IndexMutation::Upsert {
                event_id: Uuid::new_v4(),
                record: parent,
            })
            .unwrap();
        let path = FieldPath::linked([name.clone()], field);
        let split = FilterExpr::And(vec![
            FilterExpr::Lt(path.clone(), IndexValue::Integer(2)),
            FilterExpr::Gt(path.clone(), IndexValue::Integer(2)),
        ]);
        let mut query = query(tenant);
        query.filter = Some(split.clone());
        assert_eq!(index.query(&query).unwrap().len(), 1);
        query.filter = Some(FilterExpr::AnyLinked {
            link: name.clone(),
            predicate: Box::new(split),
        });
        assert!(index.query(&query).unwrap().is_empty());
        query.filter = Some(FilterExpr::AnyLinked {
            link: name,
            predicate: Box::new(FilterExpr::Gt(path, IndexValue::Integer(2))),
        });
        assert_eq!(index.query(&query).unwrap().len(), 1);
        let mut key = record(tenant, Uuid::from_u128(12), 1, 3).key;
        key.schema = target.reference;
        index
            .apply(IndexMutation::Delete {
                event_id: Uuid::new_v4(),
                key,
                source_version: 2,
            })
            .unwrap();
        assert!(index.query(&query).unwrap().is_empty());
    }

    proptest! {
        #[test]
        fn repeated_event_delivery_is_idempotent(
            tenant in 1u128..u128::MAX,
            entity in 1u128..u128::MAX,
            version in 1u64..u64::MAX,
            value in any::<i64>(),
            event in any::<u128>(),
        ) {
            let registry = registry();
            let mut index = ReferenceIndex::new(&registry);
            let mutation = IndexMutation::Upsert {
                event_id: Uuid::from_u128(event),
                record: record(
                    Uuid::from_u128(tenant),
                    Uuid::from_u128(entity),
                    version,
                    value,
                ),
            };

            prop_assert_eq!(index.apply(mutation.clone()).unwrap(), ApplyOutcome::Applied);
            let snapshot = index.records.clone();
            prop_assert_eq!(index.apply(mutation).unwrap(), ApplyOutcome::DuplicateEvent);
            prop_assert_eq!(&index.records, &snapshot);
        }

        #[test]
        fn tenant_keys_never_collide(
            tenant_a in 1u128..u128::MAX,
            tenant_b in 1u128..u128::MAX,
            entity in 1u128..u128::MAX,
        ) {
            prop_assume!(tenant_a != tenant_b);
            let registry = registry();
            let mut index = ReferenceIndex::new(&registry);
            let entity = Uuid::from_u128(entity);

            index.apply(IndexMutation::Upsert {
                event_id: Uuid::new_v4(),
                record: record(Uuid::from_u128(tenant_a), entity, 1, 10),
            }).unwrap();
            index.apply(IndexMutation::Upsert {
                event_id: Uuid::new_v4(),
                record: record(Uuid::from_u128(tenant_b), entity, 1, 20),
            }).unwrap();

            prop_assert_eq!(index.records.len(), 2);
        }

        #[test]
        fn tombstone_prevents_stale_resurrection(
            tenant in 1u128..u128::MAX,
            entity in 1u128..u128::MAX,
            delete_version in 2u64..u64::MAX,
        ) {
            let registry = registry();
            let mut index = ReferenceIndex::new(&registry);
            let tenant = Uuid::from_u128(tenant);
            let entity = Uuid::from_u128(entity);
            let initial = record(tenant, entity, 1, 10);
            let key = initial.key.clone();

            index.apply(IndexMutation::Upsert {
                event_id: Uuid::new_v4(),
                record: initial,
            }).unwrap();
            index.apply(IndexMutation::Delete {
                event_id: Uuid::new_v4(),
                key: key.clone(),
                source_version: delete_version,
            }).unwrap();
            let outcome = index.apply(IndexMutation::Upsert {
                event_id: Uuid::new_v4(),
                record: record(tenant, entity, delete_version - 1, 99),
            }).unwrap();

            prop_assert_eq!(outcome, ApplyOutcome::StaleIgnored);
            prop_assert!(!index.records.contains_key(&key));
        }
    }

    #[test]
    fn absent_and_explicit_null_have_the_same_order_key() {
        let lower = IndexValue::Integer(-1);
        let higher = IndexValue::Integer(2);
        let null = IndexValue::Null;
        let keys = [
            (Some(&lower), 0),
            (Some(&higher), 1),
            (None, 2),
            (Some(&null), 2),
        ];
        for (left, left_rank) in keys {
            for (right, right_rank) in keys {
                assert_eq!(
                    compare_optional_values(left, right),
                    left_rank.cmp(&right_rank)
                );
            }
        }
    }

    #[test]
    fn query_is_tenant_scoped_sorted_and_cursor_paginated() {
        let registry = registry();
        let mut index = ReferenceIndex::new(&registry);
        let tenant = Uuid::new_v4();
        let foreign_tenant = Uuid::new_v4();
        for value in [3, 1, 2] {
            index
                .apply(IndexMutation::Upsert {
                    event_id: Uuid::new_v4(),
                    record: record(tenant, Uuid::new_v4(), value as u64, value),
                })
                .unwrap();
        }
        index
            .apply(IndexMutation::Upsert {
                event_id: Uuid::new_v4(),
                record: record(foreign_tenant, Uuid::new_v4(), 1, 999),
            })
            .unwrap();

        let mut query = query(tenant);
        let first_page = index.query(&query).unwrap();
        let values = first_page
            .iter()
            .map(|record| record.fields[&FieldName::new("value").unwrap()].clone())
            .collect::<Vec<_>>();
        assert_eq!(values, vec![IndexValue::Integer(2), IndexValue::Integer(3)]);

        let cursor = index.cursor_for(first_page[0], &query).unwrap();
        query.pagination = Pagination::Cursor {
            first: 10,
            after: Some(CursorCodec::encode(&cursor).unwrap()),
        };
        let second_page = index.query(&query).unwrap();
        assert_eq!(
            second_page[0].fields[&FieldName::new("value").unwrap()],
            IndexValue::Integer(3)
        );
    }

    #[test]
    fn text_like_matches_postgres_wildcards_and_escape() {
        assert!(text_like_matches("Phone_Pro", "%Phone\\_Pro%"));
        assert!(text_like_matches("PhoneXPro", "%Phone_Pro%"));
        assert!(!text_like_matches("PhoneXXPro", "%Phone_Pro%"));
        assert!(text_like_matches("anything", "%"));
        assert!(text_like_matches("Привет", "Пр_вет"));
    }
}
