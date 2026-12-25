//! Storage-independent contracts for native Index sources.
//!
//! Domain owners publish typed schema and records and implement bounded replay reads.
//! The trusted Index host owns registration, authorization, query execution and storage.

pub mod admin_http;
mod error;
mod identifiers;
mod mutation;
mod mutation_projection;
pub mod public_localized_browse;
mod query;
mod query_read;
mod record;
mod schema;
mod source;
mod source_event_id;
mod source_publication;
mod value;

pub use error::DomainError;
pub use identifiers::{
    EntityKey, EntityName, FieldName, FieldPath, LinkName, LocaleKey, ModuleName, SchemaIdentity,
    SchemaRef, SchemaVersion,
};
pub use mutation::IndexMutation;
pub use mutation_projection::*;
pub use query::{
    FilterExpr, IndexQuery, IndexQueryScope, ManyOrderAggregate, OrderDirection, OrderExpr,
    Pagination, validate_filter_budget,
};
pub use query_read::{
    IndexNestedRelationItem, IndexNestedRelationProjection, IndexProjectedValue, IndexQueryItem,
    IndexQueryPage, IndexQueryReadError, IndexRelationIdentity, IndexStructuredQueryReadPort,
};
pub use record::{IndexLinkValue, IndexRecord, LinkedEntityKey};
pub use schema::{
    FieldCardinality, IndexField, IndexLink, IndexSchema, LinkCardinality, LocaleMode,
    SchemaFingerprint,
};
pub use source::{
    IndexSource, IndexSourceCursor, IndexSourceError, IndexSourceFailure, IndexSourceFailureKind,
    IndexSourceLoadBatch, IndexSourceLoadRequest, IndexSourcePage, IndexSourceScanRequest,
};
pub use source_event_id::{
    IndexSourceEventIdError, derive_index_schema_source_event_id, derive_index_source_event_id,
};
pub use source_publication::{
    IndexSourceConstructor, IndexSourcePublication, IndexSourcePublicationError,
    IndexSourcePublicationRegistrar, IndexSourcePublicationRegistrarFn,
};
pub use value::{IndexValue, IndexValueType};
