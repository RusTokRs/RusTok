//! Storage-independent contracts for native Index sources.
//!
//! Domain owners publish typed schema and records and implement bounded replay reads.
//! The trusted Index host owns registration, authorization, query execution and storage.

mod error;
mod identifiers;
mod mutation;
mod record;
mod schema;
mod source;
mod value;

pub use error::DomainError;
pub use identifiers::{
    EntityKey, EntityName, FieldName, FieldPath, LinkName, LocaleKey, ModuleName, SchemaIdentity,
    SchemaRef, SchemaVersion,
};
pub use mutation::IndexMutation;
pub use record::{IndexLinkValue, IndexRecord, LinkedEntityKey};
pub use schema::{
    FieldCardinality, IndexField, IndexLink, IndexSchema, LinkCardinality, LocaleMode,
    SchemaFingerprint,
};
pub use source::{
    IndexSource, IndexSourceCursor, IndexSourceError, IndexSourceFailure, IndexSourceFailureKind,
    IndexSourceLoadBatch, IndexSourceLoadRequest, IndexSourcePage, IndexSourceScanRequest,
};
pub use value::{IndexValue, IndexValueType};
