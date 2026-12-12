use thiserror::Error;

use crate::domain::{
    FieldCardinality, FieldPath, FilterExpr, IndexQuery, IndexValueType, LinkName,
};

use super::{QueryValidationError, SchemaRegistry, SchemaRegistryError};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AggregateOrderValidationError {
    #[error(transparent)]
    Query(#[from] QueryValidationError),
    #[error(transparent)]
    Registry(#[from] SchemaRegistryError),
    #[error("aggregate ordering requires a path that traverses a many-cardinality link: {0:?}")]
    AggregateRequiresManyLink(FieldPath),
    #[error("many-link aggregate ordering requires a supported ordered scalar field: {0:?}")]
    AggregateRequiresOrderedScalar(FieldPath),
    #[error("scoped aggregate ordering requires one mandatory positive scope through the final many-link: {0:?}")]
    AmbiguousScopedAggregateOrdering(FieldPath),
}

impl SchemaRegistry {
    /// Validate ordinary query semantics plus explicit `min_*` / `max_*` ordering
    /// over paths that cross at least one many-cardinality link.
    ///
    /// The legacy `validate_query` contract remains unchanged and continues to
    /// reject every many-link order as ambiguous. Planning and execution use this
    /// stronger boundary so aggregate ordering cannot silently inherit first-row
    /// or storage-order semantics.
    ///
    /// Both bounded offset and query-scoped cursor pages use the derived value
    /// as their order key, not the value of an arbitrary linked row.
    pub fn validate_query_with_aggregate_ordering(
        &self,
        query: &IndexQuery,
    ) -> Result<(), AggregateOrderValidationError> {
        if !query
            .order_by
            .iter()
            .any(|order| order.direction.aggregate().is_some())
        {
            return self.validate_query(query).map_err(Into::into);
        }
        query.validate_shape().map_err(QueryValidationError::from)?;

        let mut ordinary = query.clone();
        ordinary
            .order_by
            .retain(|order| order.direction.aggregate().is_none());
        self.validate_query(&ordinary)?;

        for order in query
            .order_by
            .iter()
            .filter(|order| order.direction.aggregate().is_some())
        {
            let resolved = self
                .resolve_field(&query.schema, &order.field)
                .map_err(|error| match error {
                    QueryValidationError::Registry(error) => {
                        AggregateOrderValidationError::Registry(error)
                    }
                    error => AggregateOrderValidationError::Query(error),
                })?;
            if !resolved.traverses_many {
                return Err(AggregateOrderValidationError::AggregateRequiresManyLink(
                    order.field.clone(),
                ));
            }
            matching_child_predicates(
                query.filter.as_ref(),
                &order.field,
                resolved.last_many_hop,
            )?;
            if !resolved.field.sortable {
                return Err(QueryValidationError::FieldNotSortable {
                    schema: resolved.schema.clone(),
                    field: resolved.field.name.clone(),
                }
                .into());
            }
            if resolved.field.cardinality != FieldCardinality::One
                || !is_aggregate_ordered_type(resolved.field.value_type)
            {
                return Err(
                    AggregateOrderValidationError::AggregateRequiresOrderedScalar(
                        order.field.clone(),
                    ),
                );
            }
        }

        Ok(())
    }
}

/// Resolve mandatory scopes through the final many-link. Suffix links with
/// cardinality one cannot supply a competing child, so need no extra scope.
/// No scope on the first hop still selects unrestricted aggregate ordering.
pub(crate) fn matching_child_predicates<'a>(
    filter: Option<&'a FilterExpr>,
    path: &FieldPath,
    last_many_hop: usize,
) -> Result<Vec<&'a FilterExpr>, AggregateOrderValidationError> {
    let Some(mut predicate) = filter else {
        return Ok(Vec::new());
    };
    let invalid = || AggregateOrderValidationError::AmbiguousScopedAggregateOrdering(path.clone());
    let mut scopes = Vec::new();
    for link in path.links().iter().take(last_many_hop) {
        let mut found = None;
        collect_positive_scope(predicate, link, &mut found).map_err(|()| invalid())?;
        match found {
            Some(child) => {
                scopes.push(child);
                predicate = child;
            }
            None if scopes.is_empty() => break,
            None => return Err(invalid()),
        }
    }
    Ok(scopes)
}

fn collect_positive_scope<'a>(
    filter: &'a FilterExpr,
    link: &LinkName,
    found: &mut Option<&'a FilterExpr>,
) -> Result<(), ()> {
    match filter {
        FilterExpr::And(children) => {
            for child in children {
                collect_positive_scope(child, link, found)?;
            }
        }
        FilterExpr::AnyLinked {
            link: scoped,
            predicate,
        } if scoped == link => {
            if found.is_some() {
                return Err(());
            }
            *found = Some(predicate);
        }
        FilterExpr::Or(_) | FilterExpr::Not(_) if filter.scopes_link(link) => return Err(()),
        _ => {}
    }
    Ok(())
}

fn is_aggregate_ordered_type(value_type: IndexValueType) -> bool {
    matches!(
        value_type,
        IndexValueType::Integer
            | IndexValueType::Decimal
            | IndexValueType::String
            | IndexValueType::Timestamp
    )
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::domain::{
        EntityName, FieldName, IndexField, IndexLink, IndexQueryScope, IndexSchema,
        LinkCardinality, LinkName, LocaleKey, LocaleMode, ModuleName, OrderDirection, OrderExpr,
        Pagination, SchemaRef, SchemaVersion,
    };

    fn reference(entity: &str) -> SchemaRef {
        SchemaRef {
            module: ModuleName::new("test").unwrap(),
            entity: EntityName::new(entity).unwrap(),
            version: SchemaVersion::INITIAL,
        }
    }

    fn field(name: &str, value_type: IndexValueType, sortable: bool) -> IndexField {
        IndexField {
            name: FieldName::new(name).unwrap(),
            value_type,
            cardinality: FieldCardinality::One,
            nullable: true,
            selectable: true,
            filterable: true,
            sortable,
        }
    }

    fn registry(child_type: IndexValueType, child_sortable: bool) -> SchemaRegistry {
        let child = IndexSchema {
            reference: reference("child"),
            locale_mode: LocaleMode::Required,
            fields: vec![field("score", child_type, child_sortable)],
            links: Vec::new(),
        };
        let root = IndexSchema {
            reference: reference("root"),
            locale_mode: LocaleMode::Required,
            fields: vec![field("id", child_type, true)],
            links: vec![IndexLink {
                name: LinkName::new("children").unwrap(),
                source_fields: vec![FieldName::new("id").unwrap()],
                target_schema: child.reference.clone(),
                target_fields: vec![FieldName::new("score").unwrap()],
                cardinality: LinkCardinality::Many,
            }],
        };
        let mut registry = SchemaRegistry::new();
        registry.register_batch([root, child]).unwrap();
        registry
    }

    fn query(direction: OrderDirection, linked: bool) -> IndexQuery {
        let field = if linked {
            FieldPath::linked(
                [LinkName::new("children").unwrap()],
                FieldName::new("score").unwrap(),
            )
        } else {
            FieldPath::new(FieldName::new("id").unwrap())
        };
        IndexQuery {
            scope: IndexQueryScope {
                tenant_id: Uuid::new_v4(),
                locale: Some(LocaleKey::new("en-US").unwrap()),
            },
            schema: reference("root"),
            fields: vec![FieldPath::new(FieldName::new("id").unwrap())],
            filter: None,
            order_by: vec![OrderExpr { field, direction }],
            pagination: Pagination::Offset {
                limit: 20,
                offset: 0,
            },
            include_exact_count: false,
        }
    }

    #[test]
    fn accepts_explicit_min_and_max_over_many_link() {
        for value_type in [
            IndexValueType::Integer,
            IndexValueType::Decimal,
            IndexValueType::String,
            IndexValueType::Timestamp,
        ] {
            let registry = registry(value_type, true);
            assert!(
                registry
                    .validate_query_with_aggregate_ordering(&query(OrderDirection::MinAsc, true))
                    .is_ok()
            );
            assert!(
                registry
                    .validate_query_with_aggregate_ordering(&query(OrderDirection::MaxDesc, true))
                    .is_ok()
            );
        }
    }

    #[test]
    fn scoped_aggregate_allows_a_singular_suffix_but_not_an_unscoped_many_hop() {
        let children = LinkName::new("children").unwrap();
        let path = FieldPath::linked(
            [children.clone(), LinkName::new("base_price").unwrap()],
            FieldName::new("score").unwrap(),
        );
        let predicate = FilterExpr::IsNull(
            FieldPath::linked([children.clone()], FieldName::new("score").unwrap()),
            false,
        );
        let filter = FilterExpr::AnyLinked {
            link: children,
            predicate: Box::new(predicate.clone()),
        };
        assert_eq!(
            matching_child_predicates(Some(&filter), &path, 1).unwrap(),
            vec![&predicate],
        );
        assert!(matches!(
            matching_child_predicates(Some(&filter), &path, 2),
            Err(AggregateOrderValidationError::AmbiguousScopedAggregateOrdering(_))
        ));
    }

    #[test]
    fn ordinary_many_link_order_remains_ambiguous() {
        let registry = registry(IndexValueType::Integer, true);
        assert!(matches!(
            registry.validate_query_with_aggregate_ordering(&query(OrderDirection::Asc, true)),
            Err(AggregateOrderValidationError::Query(
                QueryValidationError::AmbiguousManyLinkSort(_)
            ))
        ));
    }

    #[test]
    fn aggregate_order_requires_an_explicit_registered_path() {
        let registry = registry(IndexValueType::Integer, true);
        let mut query = query(OrderDirection::MinAsc, true);
        let wrong_link = LinkName::new("other_children").unwrap();
        query.order_by[0].field =
            FieldPath::linked([wrong_link.clone()], FieldName::new("score").unwrap());
        assert_eq!(
            registry.validate_query_with_aggregate_ordering(&query),
            Err(AggregateOrderValidationError::Query(
                QueryValidationError::UnknownLink {
                    schema: query.schema.clone(),
                    link: wrong_link,
                }
            ))
        );
        let wrong_field = FieldName::new("other_score").unwrap();
        query.order_by[0].field =
            FieldPath::linked([LinkName::new("children").unwrap()], wrong_field.clone());
        assert_eq!(
            registry.validate_query_with_aggregate_ordering(&query),
            Err(AggregateOrderValidationError::Query(
                QueryValidationError::UnknownField {
                    schema: reference("child"),
                    field: wrong_field,
                }
            ))
        );
    }

    #[test]
    fn aggregate_mode_is_rejected_on_singular_path() {
        let registry = registry(IndexValueType::Integer, true);
        assert!(matches!(
            registry.validate_query_with_aggregate_ordering(&query(OrderDirection::MinAsc, false)),
            Err(AggregateOrderValidationError::AggregateRequiresManyLink(_))
        ));
    }

    #[test]
    fn aggregate_requires_supported_sortable_scalar() {
        let uuid = registry(IndexValueType::Uuid, true);
        assert!(matches!(
            uuid.validate_query_with_aggregate_ordering(&query(OrderDirection::MaxAsc, true)),
            Err(AggregateOrderValidationError::AggregateRequiresOrderedScalar(_))
        ));

        let unsortable = registry(IndexValueType::Integer, false);
        assert!(matches!(
            unsortable
                .validate_query_with_aggregate_ordering(&query(OrderDirection::MaxDesc, true)),
            Err(AggregateOrderValidationError::Query(
                QueryValidationError::FieldNotSortable { .. }
            ))
        ));
    }

    #[test]
    fn aggregate_cursor_keeps_ordinary_validation_unchanged() {
        let registry = registry(IndexValueType::Integer, true);
        let mut query = query(OrderDirection::MinAsc, true);
        query.pagination = Pagination::Cursor {
            first: 20,
            after: None,
        };
        assert!(
            registry
                .validate_query_with_aggregate_ordering(&query)
                .is_ok()
        );
        assert!(matches!(
            registry.validate_query(&query),
            Err(QueryValidationError::AmbiguousManyLinkSort(_))
        ));
    }
}
