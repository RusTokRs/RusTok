use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{DomainError, FieldPath, IndexValue, LinkName, LocaleKey, SchemaRef};

// Encoded request continuation tokens are bounded before Base64 decoding.
pub(crate) const MAX_QUERY_CURSOR_BYTES: usize = 64 * 1024;
const MAX_CURSOR_PAGE_SIZE: u32 = 500;
const MAX_OFFSET_LIMIT: u32 = 100;
const MAX_OFFSET_DEPTH: u64 = 10_000;
const MAX_SELECTED_FIELDS: usize = 100;
const MAX_ORDER_EXPRESSIONS: usize = 8;
const MAX_FILTER_NODES: usize = 128;
const MAX_FILTER_OPERANDS: usize = 1024;
const MAX_LINK_PATH_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterExpr {
    And(Vec<FilterExpr>),
    Or(Vec<FilterExpr>),
    Not(Box<FilterExpr>),
    Eq(FieldPath, IndexValue),
    Ne(FieldPath, IndexValue),
    In(FieldPath, Vec<IndexValue>),
    Gt(FieldPath, IndexValue),
    Gte(FieldPath, IndexValue),
    Lt(FieldPath, IndexValue),
    Lte(FieldPath, IndexValue),
    Contains(FieldPath, IndexValue),
    IsNull(FieldPath, bool),
    TextLike(FieldPath, String),
    /// Require one live target of the named many-link on the current entity.
    /// Field paths remain root-qualified and may extend the current scope only through one-cardinality links.
    AnyLinked {
        link: LinkName,
        predicate: Box<FilterExpr>,
    },
}

impl FilterExpr {
    pub fn field_paths<'a>(&'a self, output: &mut Vec<&'a FieldPath>) {
        match self {
            Self::And(filters) | Self::Or(filters) => {
                for filter in filters {
                    filter.field_paths(output);
                }
            }
            Self::Not(filter)
            | Self::AnyLinked {
                predicate: filter, ..
            } => filter.field_paths(output),
            leaf => output.extend(leaf.leaf_path()),
        }
    }

    pub(crate) fn leaf_path(&self) -> Option<&FieldPath> {
        match self {
            Self::And(_) | Self::Or(_) | Self::Not(_) | Self::AnyLinked { .. } => None,
            Self::Eq(path, _)
            | Self::Ne(path, _)
            | Self::In(path, _)
            | Self::Gt(path, _)
            | Self::Gte(path, _)
            | Self::Lt(path, _)
            | Self::Lte(path, _)
            | Self::Contains(path, _)
            | Self::IsNull(path, _)
            | Self::TextLike(path, _) => Some(path),
        }
    }

    pub(crate) fn scopes_link(&self, name: &LinkName) -> bool {
        match self {
            Self::And(children) | Self::Or(children) => {
                children.iter().any(|child| child.scopes_link(name))
            }
            Self::Not(child) => child.scopes_link(name),
            Self::AnyLinked { link, .. } => link == name,
            _ => false,
        }
    }

    pub fn node_count(&self) -> usize {
        match self {
            Self::And(filters) | Self::Or(filters) => {
                1 + filters.iter().map(Self::node_count).sum::<usize>()
            }
            Self::Not(filter)
            | Self::AnyLinked {
                predicate: filter, ..
            } => 1 + filter.node_count(),
            _ => 1,
        }
    }
}

/// Charge the entire request, including multiple `In` lists and localized branches.
pub(super) fn validate_filter_budget<'a>(
    roots: impl IntoIterator<Item = &'a FilterExpr>,
) -> Result<(), DomainError> {
    let mut remaining: Vec<_> = roots.into_iter().collect();
    let mut nodes = 0;
    let mut operands = 0;
    while let Some(filter) = remaining.pop() {
        nodes += 1;
        let queued = match filter {
            FilterExpr::And(children) | FilterExpr::Or(children) => children.len(),
            FilterExpr::Not(_) | FilterExpr::AnyLinked { .. } => 1,
            _ => 0,
        };
        if nodes + remaining.len() > MAX_FILTER_NODES
            || queued > MAX_FILTER_NODES - nodes - remaining.len()
        {
            return Err(DomainError::FilterTooComplex);
        }
        match filter {
            FilterExpr::And(children) | FilterExpr::Or(children) => remaining.extend(children),
            FilterExpr::Not(child)
            | FilterExpr::AnyLinked {
                predicate: child, ..
            } => remaining.push(child.as_ref()),
            FilterExpr::In(_, values) => {
                operands += values.len().min(MAX_FILTER_OPERANDS + 1);
            }
            _ => operands += 1,
        }
        if operands > MAX_FILTER_OPERANDS {
            return Err(DomainError::TooManyFilterOperands);
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManyOrderAggregate {
    Min,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderDirection {
    Asc,
    Desc,
    MinAsc,
    MinDesc,
    MaxAsc,
    MaxDesc,
}

impl OrderDirection {
    pub const fn aggregate(self) -> Option<ManyOrderAggregate> {
        match self {
            Self::MinAsc | Self::MinDesc => Some(ManyOrderAggregate::Min),
            Self::MaxAsc | Self::MaxDesc => Some(ManyOrderAggregate::Max),
            Self::Asc | Self::Desc => None,
        }
    }

    pub const fn base_direction(self) -> Self {
        match self {
            Self::Asc | Self::MinAsc | Self::MaxAsc => Self::Asc,
            Self::Desc | Self::MinDesc | Self::MaxDesc => Self::Desc,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderExpr {
    pub field: FieldPath,
    pub direction: OrderDirection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexQueryScope {
    pub tenant_id: Uuid,
    pub locale: Option<LocaleKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Pagination {
    Cursor { first: u32, after: Option<String> },
    Offset { limit: u32, offset: u64 },
}

impl Pagination {
    pub fn validate(&self) -> Result<(), DomainError> {
        match self {
            Self::Cursor { first, after } => {
                if *first == 0 {
                    Err(DomainError::EmptyPage)
                } else if *first > MAX_CURSOR_PAGE_SIZE {
                    Err(DomainError::PageTooLarge)
                } else if after
                    .as_ref()
                    .is_some_and(|cursor| cursor.len() > MAX_QUERY_CURSOR_BYTES)
                {
                    Err(DomainError::CursorTooLarge)
                } else {
                    Ok(())
                }
            }
            Self::Offset { limit, offset } => {
                if *limit == 0 {
                    Err(DomainError::EmptyPage)
                } else if *limit > MAX_OFFSET_LIMIT {
                    Err(DomainError::OffsetLimitExceeded)
                } else if *offset > MAX_OFFSET_DEPTH {
                    Err(DomainError::OffsetTooDeep)
                } else {
                    Ok(())
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexQuery {
    pub scope: IndexQueryScope,
    pub schema: SchemaRef,
    pub fields: Vec<FieldPath>,
    pub filter: Option<FilterExpr>,
    pub order_by: Vec<OrderExpr>,
    pub pagination: Pagination,
    pub include_exact_count: bool,
}

impl IndexQuery {
    pub fn validate_shape(&self) -> Result<(), DomainError> {
        if self.fields.is_empty() {
            return Err(DomainError::EmptySelection);
        }
        if self.fields.len() > MAX_SELECTED_FIELDS {
            return Err(DomainError::TooManySelectedFields);
        }
        if self.order_by.len() > MAX_ORDER_EXPRESSIONS {
            return Err(DomainError::TooManyOrderExpressions);
        }
        validate_filter_budget(self.filter.iter())?;
        if self
            .referenced_paths()
            .into_iter()
            .any(|path| path.depth() > MAX_LINK_PATH_DEPTH)
        {
            return Err(DomainError::LinkPathTooDeep);
        }

        self.pagination.validate()
    }

    pub fn referenced_paths(&self) -> Vec<&FieldPath> {
        let mut paths = self.fields.iter().collect::<Vec<_>>();
        if let Some(filter) = &self.filter {
            filter.field_paths(&mut paths);
        }
        paths.extend(self.order_by.iter().map(|order| &order.field));
        paths
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{EntityName, FieldName, LinkName, ModuleName, SchemaVersion};

    fn schema() -> SchemaRef {
        SchemaRef {
            module: ModuleName::new("rustok-product").unwrap(),
            entity: EntityName::new("product").unwrap(),
            version: SchemaVersion::INITIAL,
        }
    }

    fn scope() -> IndexQueryScope {
        IndexQueryScope {
            tenant_id: Uuid::new_v4(),
            locale: Some(LocaleKey::new("en-US").unwrap()),
        }
    }

    fn base_query() -> IndexQuery {
        IndexQuery {
            scope: scope(),
            schema: schema(),
            fields: vec![FieldPath::new(FieldName::new("id").unwrap())],
            filter: None,
            order_by: Vec::new(),
            pagination: Pagination::Cursor {
                first: 20,
                after: None,
            },
            include_exact_count: false,
        }
    }

    #[test]
    fn explicit_many_order_modes_expose_aggregate_and_base_direction() {
        assert_eq!(OrderDirection::Asc.aggregate(), None);
        assert_eq!(OrderDirection::Desc.base_direction(), OrderDirection::Desc);
        assert_eq!(
            OrderDirection::MinAsc.aggregate(),
            Some(ManyOrderAggregate::Min)
        );
        assert_eq!(
            OrderDirection::MinDesc.base_direction(),
            OrderDirection::Desc
        );
        assert_eq!(
            OrderDirection::MaxDesc.aggregate(),
            Some(ManyOrderAggregate::Max)
        );
        assert_eq!(OrderDirection::MaxAsc.base_direction(), OrderDirection::Asc);
    }

    #[test]
    fn rejects_empty_query_selection() {
        let mut query = base_query();
        query.fields.clear();
        assert_eq!(query.validate_shape(), Err(DomainError::EmptySelection));
    }

    #[test]
    fn rejects_unbounded_pages_and_deep_offsets() {
        assert_eq!(
            Pagination::Cursor {
                first: 501,
                after: None,
            }
            .validate(),
            Err(DomainError::PageTooLarge)
        );
        assert_eq!(
            Pagination::Offset {
                limit: 20,
                offset: 10_001,
            }
            .validate(),
            Err(DomainError::OffsetTooDeep)
        );
    }

    #[test]
    fn rejects_excessive_link_depth() {
        let mut query = base_query();
        query.fields = vec![FieldPath::linked(
            (0..=MAX_LINK_PATH_DEPTH).map(|index| LinkName::new(format!("link_{index}")).unwrap()),
            FieldName::new("id").unwrap(),
        )];

        assert_eq!(query.validate_shape(), Err(DomainError::LinkPathTooDeep));
    }

    #[test]
    fn accepts_link_aware_filter_shape() {
        let mut query = base_query();
        query.filter = Some(FilterExpr::Eq(
            FieldPath::linked(
                [LinkName::new("sales_channel").unwrap()],
                FieldName::new("id").unwrap(),
            ),
            IndexValue::String("channel-eu".to_owned()),
        ));
        query.include_exact_count = true;

        assert!(query.validate_shape().is_ok());
        assert_eq!(query.referenced_paths().len(), 2);
    }
    #[test]
    fn rejects_oversized_continuation_before_decoding() {
        let oversized = Pagination::Cursor {
            first: 20,
            after: Some("A".repeat(MAX_QUERY_CURSOR_BYTES + 1)),
        };
        assert_eq!(oversized.validate(), Err(DomainError::CursorTooLarge));
        let bounded = Pagination::Cursor {
            first: 20,
            after: Some("A".repeat(MAX_QUERY_CURSOR_BYTES)),
        };
        assert!(bounded.validate().is_ok());
    }
}
