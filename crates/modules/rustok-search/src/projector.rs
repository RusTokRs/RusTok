use std::time::Instant;

use sea_orm::DatabaseConnection;
use uuid::Uuid;

use rustok_core::Result;
use rustok_telemetry::metrics;

use crate::projector_core;

// Core rows predate module-namespaced keys. The legacy document key, together
// with its type, identifies the writer even when an external type has the same name.
pub(crate) const CORE_NODE_SCOPE_SQL: &str = "(sd.entity_type = 'node' AND \
    sd.document_key = CONCAT('node:', sd.document_id::text, ':', sd.locale))";
pub(crate) const CORE_PRODUCT_SCOPE_SQL: &str = "(sd.source_module = 'commerce' AND \
    sd.entity_type = 'product' AND \
    sd.document_key = CONCAT('product:', sd.document_id::text, ':', sd.locale))";

pub(crate) const LEGACY_CHANNEL_VISIBILITY_SQL: &str =
    "sd.payload #> '{channel_visibility,allowed_channel_slugs}' IS NULL";

pub(crate) fn is_reserved_core_document_key(key: &str) -> bool {
    let mut parts = key.split(':');
    matches!(parts.next(), Some("node" | "product"))
        && parts.next().is_some_and(|id| Uuid::parse_str(id).is_ok())
        && parts.next().is_some_and(|locale| !locale.is_empty())
        && parts.next().is_none()
}

/// Native search scopes selected by the deployment's registered owners.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SearchNativeProjectionScopes {
    pub content: bool,
    pub product: bool,
}

impl SearchNativeProjectionScopes {
    /// Historical behavior for callers that construct a projector explicitly
    /// outside a deployment composition.
    pub const ALL: Self = Self {
        content: true,
        product: true,
    };
}

/// Search-owned projector facade.
///
/// Tenant rebuilds replace only the direct `node` and `product` scopes owned by
/// this projector. External Blog, Forum and future registered projection scopes
/// remain untouched until their own projectors complete an atomic replacement.
/// This prevents an early core rebuild commit from deleting the previous value
/// of a later source when that source subsequently fails.
#[derive(Clone)]
pub struct SearchProjector {
    core: projector_core::SearchProjector,
}

impl SearchProjector {
    pub fn new(db: DatabaseConnection) -> Self {
        Self::with_native_scopes(db, SearchNativeProjectionScopes::ALL)
    }

    pub fn with_native_scopes(
        db: DatabaseConnection,
        scopes: SearchNativeProjectionScopes,
    ) -> Self {
        Self {
            core: projector_core::SearchProjector::with_native_scopes(db, scopes),
        }
    }

    /// Bootstraps the scopes owned by this projector even when an external source
    /// has already populated the shared Search document store.
    pub async fn ensure_bootstrap(&self, tenant_id: Uuid) -> Result<()> {
        self.core.ensure_bootstrap(tenant_id).await
    }

    /// Replaces the direct Search-owned scopes without deleting documents owned
    /// by Blog, Forum or future projection-source stages.
    pub async fn rebuild_tenant(&self, tenant_id: Uuid) -> Result<()> {
        let started_at = Instant::now();
        let result = self.core.rebuild_tenant(tenant_id).await;
        record_scope_preserving_rebuild(tenant_id, &result, started_at);
        result
    }

    pub async fn rebuild_content_scope(&self, tenant_id: Uuid) -> Result<()> {
        self.core.rebuild_content_scope(tenant_id).await
    }

    pub async fn rebuild_product_scope(&self, tenant_id: Uuid) -> Result<()> {
        self.core.rebuild_product_scope(tenant_id).await
    }

    pub async fn upsert_node(&self, tenant_id: Uuid, node_id: Uuid) -> Result<()> {
        self.core.upsert_node(tenant_id, node_id).await
    }

    pub async fn upsert_node_locale(
        &self,
        tenant_id: Uuid,
        node_id: Uuid,
        locale: &str,
    ) -> Result<()> {
        self.core
            .upsert_node_locale(tenant_id, node_id, locale)
            .await
    }

    pub async fn delete_node(&self, tenant_id: Uuid, node_id: Uuid) -> Result<()> {
        self.core.delete_node(tenant_id, node_id).await
    }

    pub async fn delete_node_locale(
        &self,
        tenant_id: Uuid,
        node_id: Uuid,
        locale: &str,
    ) -> Result<()> {
        self.core
            .delete_node_locale(tenant_id, node_id, locale)
            .await
    }

    pub async fn reindex_category(&self, tenant_id: Uuid, category_id: Uuid) -> Result<()> {
        self.core.reindex_category(tenant_id, category_id).await
    }

    pub async fn upsert_product(&self, tenant_id: Uuid, product_id: Uuid) -> Result<()> {
        self.core.upsert_product(tenant_id, product_id).await
    }

    pub async fn delete_product(&self, tenant_id: Uuid, product_id: Uuid) -> Result<()> {
        self.core.delete_product(tenant_id, product_id).await
    }
}

fn record_scope_preserving_rebuild(tenant_id: Uuid, result: &Result<()>, started_at: Instant) {
    let status = if result.is_ok() { "success" } else { "error" };
    metrics::record_search_indexing_operation(
        "rebuild_tenant",
        "tenant",
        status,
        started_at.elapsed().as_secs_f64(),
    );
    match result {
        Ok(()) => tracing::info!(
            tenant_id = %tenant_id,
            duration_ms = started_at.elapsed().as_millis() as u64,
            "Search-owned tenant scopes rebuilt without deleting external projections"
        ),
        Err(error) => tracing::error!(
            tenant_id = %tenant_id,
            error = %error,
            duration_ms = started_at.elapsed().as_millis() as u64,
            "Search-owned tenant scope rebuild failed"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::is_reserved_core_document_key;

    #[test]
    fn reserves_legacy_keys_without_reserving_module_or_entity_names() {
        let id = "1b94c7a4-d6e0-495a-8bb9-123d5fced7ee";
        assert!(is_reserved_core_document_key(&format!("node:{id}:en")));
        assert!(is_reserved_core_document_key(&format!("product:{id}:en")));
        assert!(!is_reserved_core_document_key(&format!(
            "blog_post:{id}:en"
        )));
        assert!(!is_reserved_core_document_key(&format!(
            "node:node:{id}:{id}:en"
        )));
    }
}
