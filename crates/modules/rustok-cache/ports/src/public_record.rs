use std::{future::Future, pin::Pin, sync::Arc};

use async_trait::async_trait;
use serde_json::Value;
use uuid::Uuid;

use crate::CacheResult;

/// A trusted owner supplies the exact current publication revision. The port
/// is an optional cache, not a way to establish tenant or Channel admission.
#[derive(Clone, Copy)]
pub struct PublicRecordCacheKey<'a> {
    pub module: &'a str,
    pub tenant_id: Uuid,
    pub record_id: Uuid,
    pub revision: i64,
    pub requested_locale: &'a str,
    pub fallback_locale: Option<&'a str>,
}

pub struct RevisionedPublicRecord {
    pub revision: i64,
    pub value: Value,
}

pub type PublicRecordFill<'a> =
    Pin<Box<dyn Future<Output = CacheResult<RevisionedPublicRecord>> + Send + 'a>>;
pub type PublicRecordLoader<'a> = Box<dyn FnOnce() -> PublicRecordFill<'a> + Send + 'a>;

#[async_trait]
pub trait PublicRecordCachePort: Send + Sync {
    /// Return the cached value or fill from the authoritative loader. A
    /// different revision is never written under this key. Errors permit the
    /// caller to read the owner directly, not to serve an older cached value.
    async fn load(
        &self,
        key: PublicRecordCacheKey<'_>,
        loader: PublicRecordLoader<'_>,
    ) -> CacheResult<Value>;
}

pub type SharedPublicRecordCachePort = Arc<dyn PublicRecordCachePort>;
