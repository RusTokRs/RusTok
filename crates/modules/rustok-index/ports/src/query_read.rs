//! Selected structured query capability. It does not expose a compiler or storage handle.
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::{FieldPath, IndexQuery, IndexValue, LinkName, LocaleKey};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexProjectedValue {
    pub path: FieldPath,
    pub value: IndexValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexRelationIdentity {
    pub path: Vec<LinkName>,
    pub entity_id: Option<Uuid>,
    /// Locale of the exact target. `None` represents an unlocalized or missing target.
    pub locale: Option<LocaleKey>,
}

/// One row reached through a projection path that crosses a many-cardinality link.
/// Field values remain aligned with the complete relation identity chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexNestedRelationItem {
    pub relations: Vec<IndexRelationIdentity>,
    pub fields: Vec<IndexProjectedValue>,
}

/// Deterministic nested projection for all requested fields sharing one terminal
/// many-traversing relation path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexNestedRelationProjection {
    pub path: Vec<LinkName>,
    pub items: Vec<IndexNestedRelationItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexQueryItem {
    pub entity_id: Uuid,
    pub relations: Vec<IndexRelationIdentity>,
    pub fields: Vec<IndexProjectedValue>,
    pub nested_relations: Vec<IndexNestedRelationProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexQueryPage {
    pub items: Vec<IndexQueryItem>,
    pub exact_count: Option<u64>,
    pub has_more: bool,
    pub next_cursor: Option<String>,
}

/// Bounded failure categories, without native planner or storage diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum IndexQueryReadError {
    #[error("Index query schema is not ready")]
    SchemaNotReady,
    #[error("Index query storage is unavailable")]
    StorageUnavailable,
    #[error("Index query execution budget exceeded")]
    BudgetExceeded,
    #[error("Index query contract is invalid")]
    ContractInvalid,
}

/// A selected Index provider executes a typed, tenant-scoped query.
/// Caller authentication, operation admission and deadline policy remain with the host.
#[async_trait]
pub trait IndexStructuredQueryReadPort: Send + Sync {
    async fn execute_structured_query(
        &self,
        query: IndexQuery,
    ) -> Result<IndexQueryPage, IndexQueryReadError>;
}
