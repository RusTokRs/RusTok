use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortError, RequestContext};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorefrontSearchTransport {
    Graphql,
    NativeServer,
}

/// The embedded host caller admits the tenant and Channel first. Search owns
/// dictionary expansion, ranking and current source audience checks. The
/// module and entity are fixed by the caller's registered publication, not
/// selected by the browser.
pub struct PublicRankedSearchRequest<'a> {
    pub tenant_id: Uuid,
    pub scope: &'a RequestContext,
    pub module: &'a str,
    pub entity: &'a str,
    pub term: &'a str,
    pub limit: usize,
    pub offset: usize,
    pub transport: StorefrontSearchTransport,
}

pub struct PublicRankedHit {
    pub id: Uuid,
    pub title: String,
}

pub struct PublicRankedPage {
    pub items: Vec<PublicRankedHit>,
    pub has_more: bool,
}

#[async_trait]
pub trait PublicRankedSearchPort: Send + Sync {
    async fn search(
        &self,
        request: PublicRankedSearchRequest<'_>,
    ) -> Result<PublicRankedPage, PortError>;
}

pub type SharedPublicRankedSearchPort = Arc<dyn PublicRankedSearchPort>;
