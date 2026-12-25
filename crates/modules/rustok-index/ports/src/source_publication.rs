//! Selected registration of one source-owned schema, replay constructor and event route.
use std::sync::Arc;

use thiserror::Error;

use crate::{IndexSchema, IndexSource, IndexSourceFailure};

pub type IndexSourceConstructor<C> = fn(C) -> Result<Arc<dyn IndexSource>, IndexSourceFailure>;

/// A single exact source contribution. The selected registrar derives the
/// owner from the trusted module registration scope, never from this value.
/// The constructor must only construct a source: no SQL or background work.
pub struct IndexSourcePublication<C> {
    pub schema: IndexSchema,
    pub factory_name: String,
    pub source_name: String,
    pub event_domain: String,
    pub constructor: IndexSourceConstructor<C>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IndexSourcePublicationError {
    #[error("Index source publication requires a trusted module registration scope")]
    MissingOwnerScope,
    #[error("Index sources are already materialized")]
    AlreadyMaterialized,
    #[error("Index schema publication failed: {0}")]
    Schema(String),
    #[error("Index replay factory publication failed: {0}")]
    Factory(String),
    #[error("Index mutation event route publication failed: {0}")]
    EventRoute(String),
}

pub type IndexSourcePublicationRegistrarFn<E, C> =
    fn(&mut E, IndexSourcePublication<C>) -> Result<(), IndexSourcePublicationError>;

/// The selected Index owner binds the host's native extension/connection
/// types without importing either into this storage-independent package.
pub struct IndexSourcePublicationRegistrar<E, C>(pub IndexSourcePublicationRegistrarFn<E, C>);

impl<E, C> Clone for IndexSourcePublicationRegistrar<E, C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<E, C> Copy for IndexSourcePublicationRegistrar<E, C> {}
