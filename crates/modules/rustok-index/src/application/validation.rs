use std::collections::BTreeSet;

use thiserror::Error;

use crate::domain::{
    DomainError, EntityKey, FieldCardinality, FieldName, FieldPath, FilterExpr, IndexField,
    IndexMutation, IndexQuery, IndexRecord, IndexValue, IndexValueType, LinkCardinality, LinkName,
    LocaleMode, SchemaRef,
};

use super::{SchemaRegistry, SchemaRegistryError};

const MAX_TEXT_LIKE_PATTERN_BYTES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RecordValidationError {
    #[error("schema is not registered: {0}")]
    SchemaNotFound(SchemaRef),
    #[error("record tenant id must not be nil")]
    NilTenantId,
    #[error("record entity id must not be nil")]
    NilEntityId,
    #[error("schema {0} requires a locale")]
    LocaleRequired(SchemaRef),
    #[error("schema {0} does not permit a locale")]
    LocaleForbidden(SchemaRef),
    #[error("record source version must be greater than zero")]
    ZeroSourceVersion,
    #[error("record contains unknown field {field} for schema {schema}")]
    UnknownField { schema: SchemaRef, field: FieldName },
    #[error("record is missing required field {field} for schema {schema}")]
    MissingRequiredField { schema: SchemaRef, field: FieldName },
    #[error("field {field} for schema {schema} contains an invalid value shape or type")]
    InvalidFieldValue { schema: SchemaRef, field: FieldName },
    #[error("record contains duplicate link {link} for schema {schema}")]
    DuplicateLink { schema: SchemaRef, link: LinkName },
    #[error("record contains unknown link {link} for schema {schema}")]
    UnknownLink { schema: SchemaRef, link: LinkName },
    #[error("single-cardinality link {link} for schema {schema} has multiple targets")]
    LinkCardinalityExceeded { schema: SchemaRef, link: LinkName },
    #[error("link {link} for schema {schema} targets {actual} instead of {expected}")]
    LinkTargetSchemaMismatch {
        schema: SchemaRef,
        link: LinkName,
        expected: SchemaRef,
        actual: SchemaRef,
    },
    #[error("link {link} for schema {schema} contains duplicate target {target}")]
    DuplicateLinkTarget {
        schema: SchemaRef,
        link: LinkName,
        target: String,
    },
    #[error("link {link} target locale is invalid for schema {target_schema}")]
    InvalidLinkTargetLocale {
        link: LinkName,
        target_schema: SchemaRef,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum QueryValidationError {
    #[error(transparent)]
    InvalidShape(#[from] DomainError),
    #[error(transparent)]
    Registry(#[from] SchemaRegistryError),
    #[error("query tenant id must not be nil")]
    NilTenantId,
    #[error("schema {0} requires a query locale")]
    LocaleRequired(SchemaRef),
    #[error("schema {0} does not permit a query locale")]
    LocaleForbidden(SchemaRef),
    #[error("schema {schema} has no link named {link}")]
    UnknownLink { schema: SchemaRef, link: LinkName },
    #[error("schema {schema} has no field named {field}")]
    UnknownField { schema: SchemaRef, field: FieldName },
    #[error("field {field} on schema {schema} is not selectable")]
    FieldNotSelectable { schema: SchemaRef, field: FieldName },
    #[error("field {field} on schema {schema} is not filterable")]
    FieldNotFilterable { schema: SchemaRef, field: FieldName },
    #[error("field {field} on schema {schema} is not sortable")]
    FieldNotSortable { schema: SchemaRef, field: FieldName },
    #[error("sorting through a many-cardinality link is ambiguous: {0:?}")]
    AmbiguousManyLinkSort(FieldPath),
    #[error("operator {operator} is not valid for field {field} on schema {schema}")]
    InvalidOperator {
        schema: SchemaRef,
        field: FieldName,
        operator: &'static str,
    },
    #[error("scoped filter requires a many-cardinality link: {0}")]
    ScopedFilterRequiresManyLink(LinkName),
    #[error(
        "field path {path:?} must stay within scope {link} and traverse only one-cardinality links beyond it"
    )]
    ScopedFilterPath { link: LinkName, path: FieldPath },
    #[error("filter value does not match field {field} on schema {schema}")]
    InvalidFilterValue { schema: SchemaRef, field: FieldName },
    #[error("text-like filter pattern exceeds {maximum} UTF-8 bytes: {actual}")]
    TextLikePatternTooLong { maximum: usize, actual: usize },
    #[error("text-like filter pattern contains a NUL byte")]
    TextLikePatternContainsNul,
    #[error("text-like filter pattern ends with an unpaired escape character")]
    TextLikePatternDanglingEscape,
    #[error("logical filter {operator} must contain at least one child")]
    EmptyLogicalFilter { operator: &'static str },
    #[error("IN filter must contain at least one value")]
    EmptyInFilter,
}

pub(super) struct ResolvedField<'a> {
    pub(super) schema: &'a SchemaRef,
    pub(super) field: &'a IndexField,
    pub(super) traverses_many: bool,
    pub(super) last_many_hop: usize,
}

impl SchemaRegistry {
    pub fn validate_mutation(&self, mutation: &IndexMutation) -> Result<(), RecordValidationError> {
        match mutation {
            IndexMutation::Upsert { record, .. } => self.validate_record(record),
            IndexMutation::Delete {
                key,
                source_version,
                ..
            } => self.validate_delete(key, *source_version),
        }
    }

    pub fn validate_record(&self, record: &IndexRecord) -> Result<(), RecordValidationError> {
        let registered = self
            .get(&record.key.schema)
            .ok_or_else(|| RecordValidationError::SchemaNotFound(record.key.schema.clone()))?;
        let schema = &registered.schema;

        validate_entity_key(&record.key, schema.locale_mode)?;
        if record.source_version == 0 {
            return Err(RecordValidationError::ZeroSourceVersion);
        }

        for (name, value) in &record.fields {
            let field = schema
                .fields
                .iter()
                .find(|field| field.name == *name)
                .ok_or_else(|| RecordValidationError::UnknownField {
                    schema: schema.reference.clone(),
                    field: name.clone(),
                })?;
            if !valid_field_value(field, value) {
                return Err(RecordValidationError::InvalidFieldValue {
                    schema: schema.reference.clone(),
                    field: name.clone(),
                });
            }
        }

        for field in &schema.fields {
            if !field.nullable && !record.fields.contains_key(&field.name) {
                return Err(RecordValidationError::MissingRequiredField {
                    schema: schema.reference.clone(),
                    field: field.name.clone(),
                });
            }
        }

        let mut link_names = BTreeSet::new();
        for link_value in &record.links {
            if !link_names.insert(link_value.name.clone()) {
                return Err(RecordValidationError::DuplicateLink {
                    schema: schema.reference.clone(),
                    link: link_value.name.clone(),
                });
            }

            let definition = schema
                .links
                .iter()
                .find(|link| link.name == link_value.name)
                .ok_or_else(|| RecordValidationError::UnknownLink {
                    schema: schema.reference.clone(),
                    link: link_value.name.clone(),
                })?;

            if definition.cardinality == LinkCardinality::One && link_value.targets.len() > 1 {
                return Err(RecordValidationError::LinkCardinalityExceeded {
                    schema: schema.reference.clone(),
                    link: link_value.name.clone(),
                });
            }

            let mut targets = BTreeSet::new();
            for target in &link_value.targets {
                if target.entity_id.is_nil() {
                    return Err(RecordValidationError::NilEntityId);
                }
                if target.schema != definition.target_schema {
                    return Err(RecordValidationError::LinkTargetSchemaMismatch {
                        schema: schema.reference.clone(),
                        link: link_value.name.clone(),
                        expected: definition.target_schema.clone(),
                        actual: target.schema.clone(),
                    });
                }
                if !targets.insert(target.clone()) {
                    return Err(RecordValidationError::DuplicateLinkTarget {
                        schema: schema.reference.clone(),
                        link: link_value.name.clone(),
                        target: format!("{}:{}", target.schema, target.entity_id),
                    });
                }

                let target_schema = self
                    .get(&target.schema)
                    .ok_or_else(|| RecordValidationError::SchemaNotFound(target.schema.clone()))?;
                if !locale_presence_is_valid(
                    target_schema.schema.locale_mode,
                    target.locale.is_some(),
                ) {
                    return Err(RecordValidationError::InvalidLinkTargetLocale {
                        link: link_value.name.clone(),
                        target_schema: target.schema.clone(),
                    });
                }
            }
        }

        Ok(())
    }

    fn validate_delete(
        &self,
        key: &EntityKey,
        source_version: u64,
    ) -> Result<(), RecordValidationError> {
        let registered = self
            .get(&key.schema)
            .ok_or_else(|| RecordValidationError::SchemaNotFound(key.schema.clone()))?;
        validate_entity_key(key, registered.schema.locale_mode)?;
        if source_version == 0 {
            return Err(RecordValidationError::ZeroSourceVersion);
        }
        Ok(())
    }

    pub fn validate_query(&self, query: &IndexQuery) -> Result<(), QueryValidationError> {
        query.validate_shape()?;
        if query.scope.tenant_id.is_nil() {
            return Err(QueryValidationError::NilTenantId);
        }

        let root = self
            .get(&query.schema)
            .ok_or_else(|| SchemaRegistryError::SchemaNotFound(query.schema.clone()))?;
        validate_query_locale(
            &root.schema.reference,
            root.schema.locale_mode,
            query.scope.locale.is_some(),
        )?;

        for path in &query.fields {
            let resolved = self.resolve_field(&query.schema, path)?;
            if !resolved.field.selectable {
                return Err(QueryValidationError::FieldNotSelectable {
                    schema: resolved.schema.clone(),
                    field: resolved.field.name.clone(),
                });
            }
        }

        if let Some(filter) = &query.filter {
            self.validate_filter(&query.schema, &query.schema, &[], filter)?;
        }

        for order in &query.order_by {
            let resolved = self.resolve_field(&query.schema, &order.field)?;
            if resolved.traverses_many {
                return Err(QueryValidationError::AmbiguousManyLinkSort(
                    order.field.clone(),
                ));
            }
            if !resolved.field.sortable {
                return Err(QueryValidationError::FieldNotSortable {
                    schema: resolved.schema.clone(),
                    field: resolved.field.name.clone(),
                });
            }
        }

        Ok(())
    }

    fn validate_filter(
        &self,
        root: &SchemaRef,
        current: &SchemaRef,
        scope_path: &[LinkName],
        filter: &FilterExpr,
    ) -> Result<(), QueryValidationError> {
        if let Some(link) = scope_path.last()
            && let Some(path) = filter.leaf_path()
            && (!path.links().starts_with(scope_path)
                || (path.links().len() > scope_path.len()
                    && self.resolve_field(root, path)?.last_many_hop > scope_path.len()))
        {
            return Err(QueryValidationError::ScopedFilterPath {
                link: link.clone(),
                path: path.clone(),
            });
        }
        match filter {
            FilterExpr::And(children) => {
                if children.is_empty() {
                    return Err(QueryValidationError::EmptyLogicalFilter { operator: "and" });
                }
                for child in children {
                    self.validate_filter(root, current, scope_path, child)?;
                }
            }
            FilterExpr::Or(children) => {
                if children.is_empty() {
                    return Err(QueryValidationError::EmptyLogicalFilter { operator: "or" });
                }
                for child in children {
                    self.validate_filter(root, current, scope_path, child)?;
                }
            }
            FilterExpr::Not(child) => self.validate_filter(root, current, scope_path, child)?,
            FilterExpr::AnyLinked { link, predicate } => {
                let registered = self
                    .get(current)
                    .ok_or_else(|| SchemaRegistryError::SchemaNotFound(current.clone()))?;
                let definition = registered
                    .schema
                    .links
                    .iter()
                    .find(|definition| definition.name == *link)
                    .ok_or_else(|| QueryValidationError::UnknownLink {
                        schema: current.clone(),
                        link: link.clone(),
                    })?;
                if definition.cardinality != LinkCardinality::Many {
                    return Err(QueryValidationError::ScopedFilterRequiresManyLink(
                        link.clone(),
                    ));
                }
                let mut child_path = scope_path.to_vec();
                child_path.push(link.clone());
                self.validate_filter(root, &definition.target_schema, &child_path, predicate)?;
            }
            FilterExpr::Eq(path, value) | FilterExpr::Ne(path, value) => {
                self.validate_scalar_filter(
                    root,
                    path,
                    std::slice::from_ref(value),
                    "equality",
                    false,
                )?;
            }
            FilterExpr::In(path, values) => {
                if values.is_empty() {
                    return Err(QueryValidationError::EmptyInFilter);
                }
                self.validate_scalar_filter(root, path, values, "in", false)?;
            }
            FilterExpr::Gt(path, value)
            | FilterExpr::Gte(path, value)
            | FilterExpr::Lt(path, value)
            | FilterExpr::Lte(path, value) => {
                self.validate_scalar_filter(
                    root,
                    path,
                    std::slice::from_ref(value),
                    "range",
                    true,
                )?;
            }
            FilterExpr::Contains(path, value) => {
                let resolved = self.resolve_filterable_field(root, path)?;
                if resolved.field.cardinality != FieldCardinality::Many {
                    return Err(QueryValidationError::InvalidOperator {
                        schema: resolved.schema.clone(),
                        field: resolved.field.name.clone(),
                        operator: "contains",
                    });
                }
                if !scalar_matches_type(value, resolved.field.value_type) {
                    return Err(QueryValidationError::InvalidFilterValue {
                        schema: resolved.schema.clone(),
                        field: resolved.field.name.clone(),
                    });
                }
            }
            FilterExpr::IsNull(path, _) => {
                let resolved = self.resolve_filterable_field(root, path)?;
                if !resolved.field.nullable {
                    return Err(QueryValidationError::InvalidOperator {
                        schema: resolved.schema.clone(),
                        field: resolved.field.name.clone(),
                        operator: "is_null",
                    });
                }
            }
            FilterExpr::TextLike(path, pattern) => {
                let resolved = self.resolve_filterable_field(root, path)?;
                if resolved.field.cardinality != FieldCardinality::One
                    || resolved.field.value_type != IndexValueType::String
                {
                    return Err(QueryValidationError::InvalidOperator {
                        schema: resolved.schema.clone(),
                        field: resolved.field.name.clone(),
                        operator: "text_like",
                    });
                }
                validate_text_like_pattern(pattern)?;
            }
        }
        Ok(())
    }

    fn validate_scalar_filter(
        &self,
        root: &SchemaRef,
        path: &FieldPath,
        values: &[IndexValue],
        operator: &'static str,
        require_ordered: bool,
    ) -> Result<(), QueryValidationError> {
        let resolved = self.resolve_filterable_field(root, path)?;
        if resolved.field.cardinality != FieldCardinality::One {
            return Err(QueryValidationError::InvalidOperator {
                schema: resolved.schema.clone(),
                field: resolved.field.name.clone(),
                operator,
            });
        }
        if require_ordered && !is_ordered_type(resolved.field.value_type) {
            return Err(QueryValidationError::InvalidOperator {
                schema: resolved.schema.clone(),
                field: resolved.field.name.clone(),
                operator,
            });
        }
        if values
            .iter()
            .any(|value| !scalar_matches_type(value, resolved.field.value_type))
        {
            return Err(QueryValidationError::InvalidFilterValue {
                schema: resolved.schema.clone(),
                field: resolved.field.name.clone(),
            });
        }
        Ok(())
    }

    fn resolve_filterable_field<'a>(
        &'a self,
        root: &SchemaRef,
        path: &FieldPath,
    ) -> Result<ResolvedField<'a>, QueryValidationError> {
        let resolved = self.resolve_field(root, path)?;
        if !resolved.field.filterable {
            return Err(QueryValidationError::FieldNotFilterable {
                schema: resolved.schema.clone(),
                field: resolved.field.name.clone(),
            });
        }
        Ok(resolved)
    }

    /// Resolve an explicitly named logical path without storage aliases or bindings.
    pub(super) fn resolve_field<'a>(
        &'a self,
        root: &SchemaRef,
        path: &FieldPath,
    ) -> Result<ResolvedField<'a>, QueryValidationError> {
        let mut registered = self
            .get(root)
            .ok_or_else(|| SchemaRegistryError::SchemaNotFound(root.clone()))?;
        let mut last_many_hop = 0;

        for (index, link_name) in path.links().iter().enumerate() {
            let link = registered
                .schema
                .links
                .iter()
                .find(|link| link.name == *link_name)
                .ok_or_else(|| QueryValidationError::UnknownLink {
                    schema: registered.schema.reference.clone(),
                    link: link_name.clone(),
                })?;
            if link.cardinality == LinkCardinality::Many {
                last_many_hop = index + 1;
            }
            registered = self
                .get(&link.target_schema)
                .ok_or_else(|| SchemaRegistryError::SchemaNotFound(link.target_schema.clone()))?;
        }

        let field = registered
            .schema
            .fields
            .iter()
            .find(|field| field.name == *path.field())
            .ok_or_else(|| QueryValidationError::UnknownField {
                schema: registered.schema.reference.clone(),
                field: path.field().clone(),
            })?;

        Ok(ResolvedField {
            schema: &registered.schema.reference,
            field,
            traverses_many: last_many_hop > 0,
            last_many_hop,
        })
    }
}

fn validate_text_like_pattern(pattern: &str) -> Result<(), QueryValidationError> {
    let actual = pattern.len();
    if actual > MAX_TEXT_LIKE_PATTERN_BYTES {
        return Err(QueryValidationError::TextLikePatternTooLong {
            maximum: MAX_TEXT_LIKE_PATTERN_BYTES,
            actual,
        });
    }
    if pattern.contains('\0') {
        return Err(QueryValidationError::TextLikePatternContainsNul);
    }

    let mut escaped = false;
    for character in pattern.chars() {
        if escaped {
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        }
    }
    if escaped {
        return Err(QueryValidationError::TextLikePatternDanglingEscape);
    }
    Ok(())
}

fn validate_entity_key(
    key: &EntityKey,
    locale_mode: LocaleMode,
) -> Result<(), RecordValidationError> {
    if key.tenant_id.is_nil() {
        return Err(RecordValidationError::NilTenantId);
    }
    if key.entity_id.is_nil() {
        return Err(RecordValidationError::NilEntityId);
    }
    validate_record_locale(&key.schema, locale_mode, key.locale.is_some())
}

fn validate_record_locale(
    schema: &SchemaRef,
    mode: LocaleMode,
    has_locale: bool,
) -> Result<(), RecordValidationError> {
    match (mode, has_locale) {
        (LocaleMode::Required, false) => Err(RecordValidationError::LocaleRequired(schema.clone())),
        (LocaleMode::None, true) => Err(RecordValidationError::LocaleForbidden(schema.clone())),
        _ => Ok(()),
    }
}

fn validate_query_locale(
    schema: &SchemaRef,
    mode: LocaleMode,
    has_locale: bool,
) -> Result<(), QueryValidationError> {
    match (mode, has_locale) {
        (LocaleMode::Required, false) => Err(QueryValidationError::LocaleRequired(schema.clone())),
        (LocaleMode::None, true) => Err(QueryValidationError::LocaleForbidden(schema.clone())),
        _ => Ok(()),
    }
}

fn locale_presence_is_valid(mode: LocaleMode, has_locale: bool) -> bool {
    !matches!(
        (mode, has_locale),
        (LocaleMode::Required, false) | (LocaleMode::None, true)
    )
}

fn valid_field_value(field: &IndexField, value: &IndexValue) -> bool {
    match value {
        IndexValue::Null => field.nullable,
        IndexValue::List(values) => {
            field.cardinality == FieldCardinality::Many
                && values
                    .iter()
                    .all(|value| scalar_matches_type(value, field.value_type))
        }
        value => {
            field.cardinality == FieldCardinality::One
                && scalar_matches_type(value, field.value_type)
        }
    }
}

fn scalar_matches_type(value: &IndexValue, expected: IndexValueType) -> bool {
    value.is_storable_scalar() && value.value_type() == Some(expected)
}

fn is_ordered_type(value_type: IndexValueType) -> bool {
    matches!(
        value_type,
        IndexValueType::Integer
            | IndexValueType::Decimal
            | IndexValueType::String
            | IndexValueType::Uuid
            | IndexValueType::Timestamp
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use uuid::Uuid;

    use super::*;
    use crate::domain::{
        EntityKey, EntityName, IndexLink, IndexLinkValue, IndexQueryScope, IndexSchema,
        LinkedEntityKey, ModuleName, OrderDirection, OrderExpr, Pagination, SchemaVersion,
    };

    fn reference(entity: &str) -> SchemaRef {
        SchemaRef {
            module: ModuleName::new("rustok-product").unwrap(),
            entity: EntityName::new(entity).unwrap(),
            version: SchemaVersion::INITIAL,
        }
    }

    fn field(name: &str, value_type: IndexValueType) -> IndexField {
        IndexField {
            name: FieldName::new(name).unwrap(),
            value_type,
            cardinality: FieldCardinality::One,
            nullable: false,
            selectable: true,
            filterable: true,
            sortable: true,
        }
    }

    fn registry() -> SchemaRegistry {
        let channel = IndexSchema {
            reference: reference("sales_channel"),
            locale_mode: LocaleMode::None,
            fields: vec![field("id", IndexValueType::Uuid)],
            links: Vec::new(),
        };
        let product = IndexSchema {
            reference: reference("product"),
            locale_mode: LocaleMode::Required,
            fields: vec![
                field("id", IndexValueType::Uuid),
                field("title", IndexValueType::String),
                field("sales_channel_id", IndexValueType::Uuid),
            ],
            links: vec![IndexLink {
                name: LinkName::new("sales_channel").unwrap(),
                source_fields: vec![FieldName::new("sales_channel_id").unwrap()],
                target_schema: channel.reference.clone(),
                target_fields: vec![FieldName::new("id").unwrap()],
                cardinality: LinkCardinality::Many,
            }],
        };

        let mut registry = SchemaRegistry::new();
        registry.register_batch([product, channel]).unwrap();
        registry
    }

    fn query_scope() -> IndexQueryScope {
        IndexQueryScope {
            tenant_id: Uuid::new_v4(),
            locale: Some(crate::domain::LocaleKey::new("en-US").unwrap()),
        }
    }

    #[test]
    fn validates_tenant_scoped_localized_record() {
        let registry = registry();
        let channel_id = Uuid::new_v4();
        let record = IndexRecord {
            key: EntityKey {
                tenant_id: Uuid::new_v4(),
                schema: reference("product"),
                entity_id: Uuid::new_v4(),
                locale: Some(crate::domain::LocaleKey::new("en-US").unwrap()),
            },
            source_version: 1,
            fields: BTreeMap::from([
                (
                    FieldName::new("id").unwrap(),
                    IndexValue::Uuid(Uuid::new_v4()),
                ),
                (
                    FieldName::new("title").unwrap(),
                    IndexValue::String("Example".to_owned()),
                ),
                (
                    FieldName::new("sales_channel_id").unwrap(),
                    IndexValue::Uuid(channel_id),
                ),
            ]),
            links: vec![IndexLinkValue {
                name: LinkName::new("sales_channel").unwrap(),
                targets: vec![LinkedEntityKey {
                    schema: reference("sales_channel"),
                    entity_id: channel_id,
                    locale: None,
                }],
            }],
        };

        assert!(registry.validate_record(&record).is_ok());
    }

    #[test]
    fn rejects_missing_required_locale() {
        let registry = registry();
        let record = IndexRecord {
            key: EntityKey {
                tenant_id: Uuid::new_v4(),
                schema: reference("product"),
                entity_id: Uuid::new_v4(),
                locale: None,
            },
            source_version: 1,
            fields: BTreeMap::new(),
            links: Vec::new(),
        };

        assert!(matches!(
            registry.validate_record(&record),
            Err(RecordValidationError::LocaleRequired(_))
        ));
    }

    #[test]
    fn validates_linked_selection_and_root_ordering() {
        let registry = registry();
        let query = IndexQuery {
            scope: query_scope(),
            schema: reference("product"),
            fields: vec![FieldPath::linked(
                [LinkName::new("sales_channel").unwrap()],
                FieldName::new("id").unwrap(),
            )],
            filter: Some(FilterExpr::Eq(
                FieldPath::new(FieldName::new("id").unwrap()),
                IndexValue::Uuid(Uuid::new_v4()),
            )),
            order_by: vec![OrderExpr {
                field: FieldPath::new(FieldName::new("id").unwrap()),
                direction: OrderDirection::Asc,
            }],
            pagination: Pagination::Cursor {
                first: 20,
                after: None,
            },
            include_exact_count: true,
        };

        assert!(registry.validate_query(&query).is_ok());
    }

    #[test]
    fn linked_in_validates_every_operand_at_the_budget_boundary() {
        let registry = registry();
        let linked = FieldPath::linked(
            [LinkName::new("sales_channel").unwrap()],
            FieldName::new("id").unwrap(),
        );
        let mut query = IndexQuery {
            scope: query_scope(),
            schema: reference("product"),
            fields: vec![FieldPath::new(FieldName::new("id").unwrap())],
            filter: None,
            order_by: Vec::new(),
            pagination: Pagination::Cursor {
                first: 20,
                after: None,
            },
            include_exact_count: true,
        };
        let mut values: Vec<_> = (1..=1024)
            .map(|id| IndexValue::Uuid(Uuid::from_u128(id)))
            .collect();
        query.filter = Some(FilterExpr::In(linked.clone(), values.clone()));
        assert!(registry.plan_query(&query).is_ok());

        values.push(IndexValue::Uuid(Uuid::new_v4()));
        query.filter = Some(FilterExpr::In(linked.clone(), values.clone()));
        assert_eq!(
            registry.validate_query(&query),
            Err(QueryValidationError::InvalidShape(
                DomainError::TooManyFilterOperands
            )),
        );

        values.truncate(1023);
        for invalid in [IndexValue::Integer(7), IndexValue::Null] {
            values.push(invalid);
            query.filter = Some(FilterExpr::In(linked.clone(), values.clone()));
            assert_eq!(
                registry.validate_query(&query),
                Err(QueryValidationError::InvalidFilterValue {
                    schema: reference("sales_channel"),
                    field: FieldName::new("id").unwrap(),
                }),
            );
            values.pop();
        }
    }

    #[test]
    fn validates_bounded_text_like_only_for_scalar_strings() {
        let registry = registry();
        let mut query = IndexQuery {
            scope: query_scope(),
            schema: reference("product"),
            fields: vec![FieldPath::new(FieldName::new("id").unwrap())],
            filter: Some(FilterExpr::TextLike(
                FieldPath::new(FieldName::new("title").unwrap()),
                "%phone\\_%".to_owned(),
            )),
            order_by: Vec::new(),
            pagination: Pagination::Cursor {
                first: 20,
                after: None,
            },
            include_exact_count: false,
        };
        assert!(registry.validate_query(&query).is_ok());

        query.filter = Some(FilterExpr::TextLike(
            FieldPath::new(FieldName::new("id").unwrap()),
            "%id%".to_owned(),
        ));
        assert!(matches!(
            registry.validate_query(&query),
            Err(QueryValidationError::InvalidOperator {
                operator: "text_like",
                ..
            })
        ));

        query.filter = Some(FilterExpr::TextLike(
            FieldPath::new(FieldName::new("title").unwrap()),
            "dangling\\".to_owned(),
        ));
        assert_eq!(
            registry.validate_query(&query),
            Err(QueryValidationError::TextLikePatternDanglingEscape)
        );
    }

    #[test]
    fn rejects_ordering_through_many_link() {
        let registry = registry();
        let linked_id = FieldPath::linked(
            [LinkName::new("sales_channel").unwrap()],
            FieldName::new("id").unwrap(),
        );
        let query = IndexQuery {
            scope: query_scope(),
            schema: reference("product"),
            fields: vec![FieldPath::new(FieldName::new("id").unwrap())],
            filter: None,
            order_by: vec![OrderExpr {
                field: linked_id.clone(),
                direction: OrderDirection::Asc,
            }],
            pagination: Pagination::Cursor {
                first: 20,
                after: None,
            },
            include_exact_count: false,
        };

        assert_eq!(
            registry.validate_query(&query),
            Err(QueryValidationError::AmbiguousManyLinkSort(linked_id))
        );
    }
}
