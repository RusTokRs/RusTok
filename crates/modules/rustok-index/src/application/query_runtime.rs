use std::{fmt, sync::Arc, time::Instant};

use async_trait::async_trait;
use rustok_index_ports::{IndexQueryReadError, IndexStructuredQueryReadPort};

use crate::domain::{IndexQuery, LocalizedEntityQuery};

use super::{IndexQueryExecutionError, IndexQueryPage, IndexQueryPort};

/// Cloneable transport-neutral Index query capability published by executable hosts.
///
/// Construction is crate-owned so production hosts cannot wrap an arbitrary adapter while
/// claiming the canonical Index runtime. Consumers depend only on [`IndexQueryPort`] and do
/// not receive the PostgreSQL connection or mutable schema-registry internals.
#[derive(Clone)]
pub struct SharedIndexQueryRuntime {
    port: Arc<dyn IndexQueryPort>,
}

impl SharedIndexQueryRuntime {
    pub(crate) fn new(port: Arc<dyn IndexQueryPort>) -> Self {
        Self { port }
    }

    pub fn shared_port(&self) -> Arc<dyn IndexQueryPort> {
        self.port.clone()
    }

    /// Portable read capability selected from the existing host-owned runtime.
    pub fn structured_read_port(&self) -> Arc<dyn IndexStructuredQueryReadPort> {
        Arc::new(self.clone())
    }
}

impl fmt::Debug for SharedIndexQueryRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SharedIndexQueryRuntime")
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl IndexQueryPort for SharedIndexQueryRuntime {
    async fn execute_query(
        &self,
        query: IndexQuery,
    ) -> Result<IndexQueryPage, IndexQueryExecutionError> {
        self.port.execute_query(query).await
    }

    async fn execute_localized_query(
        &self,
        query: LocalizedEntityQuery,
    ) -> Result<IndexQueryPage, IndexQueryExecutionError> {
        self.port.execute_localized_query(query).await
    }
    async fn execute_localized_query_before(
        &self,
        query: LocalizedEntityQuery,
        deadline: Instant,
    ) -> Result<IndexQueryPage, IndexQueryExecutionError> {
        self.port
            .execute_localized_query_before(query, deadline)
            .await
    }
}

fn public_query_read_error(error: IndexQueryExecutionError) -> IndexQueryReadError {
    match error {
        IndexQueryExecutionError::SchemaNotReady { .. } => IndexQueryReadError::SchemaNotReady,
        IndexQueryExecutionError::Storage { .. } => IndexQueryReadError::StorageUnavailable,
        IndexQueryExecutionError::BudgetExceeded { .. } => IndexQueryReadError::BudgetExceeded,
        IndexQueryExecutionError::Plan(_)
        | IndexQueryExecutionError::Build(_)
        | IndexQueryExecutionError::LocalizedBuild(_)
        | IndexQueryExecutionError::Decode(_)
        | IndexQueryExecutionError::LocalizedDecode(_)
        | IndexQueryExecutionError::UnsupportedBackend
        | IndexQueryExecutionError::MissingExactCountRow
        | IndexQueryExecutionError::InvalidRowColumn { .. }
        | IndexQueryExecutionError::ContractPreparation { .. } => {
            IndexQueryReadError::ContractInvalid
        }
    }
}

#[async_trait]
impl IndexStructuredQueryReadPort for SharedIndexQueryRuntime {
    async fn execute_structured_query(
        &self,
        query: IndexQuery,
    ) -> Result<IndexQueryPage, IndexQueryReadError> {
        self.port
            .execute_query(query)
            .await
            .map_err(public_query_read_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PersistedSchemaReadinessFailure, SchemaRef};
    use rustok_index_ports::{
        EntityName, FieldName, FieldPath, IndexQueryScope, ModuleName, Pagination, SchemaVersion,
    };
    use std::sync::Mutex;
    use uuid::Uuid;

    struct CapturingQueryPort {
        query: Mutex<Option<IndexQuery>>,
    }

    #[async_trait]
    impl IndexQueryPort for CapturingQueryPort {
        async fn execute_query(
            &self,
            query: IndexQuery,
        ) -> Result<IndexQueryPage, IndexQueryExecutionError> {
            *self.query.lock().unwrap() = Some(query);
            Ok(IndexQueryPage {
                items: Vec::new(),
                exact_count: None,
                has_more: false,
                next_cursor: None,
            })
        }
    }

    fn query() -> IndexQuery {
        IndexQuery {
            scope: IndexQueryScope {
                tenant_id: Uuid::from_u128(1),
                locale: None,
            },
            schema: SchemaRef {
                module: ModuleName::new("social_graph").unwrap(),
                entity: EntityName::new("relation").unwrap(),
                version: SchemaVersion::new(1),
            },
            fields: vec![FieldPath::new(FieldName::new("target_user_id").unwrap())],
            filter: None,
            order_by: Vec::new(),
            pagination: Pagination::Offset {
                limit: 1,
                offset: 0,
            },
            include_exact_count: false,
        }
    }

    #[tokio::test]
    async fn selected_structured_query_retains_exact_request() {
        let native = Arc::new(CapturingQueryPort {
            query: Mutex::new(None),
        });
        let selected = SharedIndexQueryRuntime::new(native.clone()).structured_read_port();
        let request = query();
        let page = selected
            .execute_structured_query(request.clone())
            .await
            .unwrap();
        assert!(page.items.is_empty());
        assert_eq!(*native.query.lock().unwrap(), Some(request));
    }

    #[test]
    fn selected_structured_query_bounds_native_failures() {
        assert_eq!(
            public_query_read_error(IndexQueryExecutionError::SchemaNotReady {
                reference: query().schema,
                reason: PersistedSchemaReadinessFailure::Missing,
            }),
            IndexQueryReadError::SchemaNotReady
        );
        assert_eq!(
            public_query_read_error(IndexQueryExecutionError::storage(
                "read",
                "sensitive details"
            )),
            IndexQueryReadError::StorageUnavailable
        );
        assert_eq!(
            public_query_read_error(IndexQueryExecutionError::BudgetExceeded { stage: "query" }),
            IndexQueryReadError::BudgetExceeded
        );
        assert_eq!(
            public_query_read_error(IndexQueryExecutionError::UnsupportedBackend),
            IndexQueryReadError::ContractInvalid
        );
    }
}
