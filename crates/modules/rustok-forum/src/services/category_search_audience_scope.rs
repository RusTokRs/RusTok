use crate::ports::taxonomy::ForumTaxonomyPort;
use rustok_api::{PortContext, StorageScope};
use rustok_core::SecurityContext;
use sea_orm::DatabaseConnection;
use std::sync::Arc;
use uuid::Uuid;

use crate::audience::SharedForumAudienceFactsPort;
use crate::dto::CategoryTreeQuery;
use crate::error::{ForumError, ForumResult};

use super::category_audience_read::ForumCategoryAudienceReadService;
use super::category_search_scope::{
    ForumSearchCategoryScope, expand_search_category_scope_from_visible_tree,
    normalize_requested_category_ids,
};
use super::engagement_mode::ForumSettingsProviders;

/// Forum-owned category subtree scope after the complete delivered category
/// audience decision has been applied for the exact viewer.
pub struct ForumSearchCategoryAudienceScopeService {
    category_reads: ForumCategoryAudienceReadService,
}

impl ForumSearchCategoryAudienceScopeService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            category_reads: ForumCategoryAudienceReadService::new(db),
        }
    }

    pub fn with_audience_facts(
        db: DatabaseConnection,
        facts_port: SharedForumAudienceFactsPort,
    ) -> Self {
        Self {
            category_reads: ForumCategoryAudienceReadService::with_audience_facts(db, facts_port),
        }
    }

    pub fn with_taxonomy_port(mut self, port: Arc<dyn ForumTaxonomyPort>) -> Self {
        self.category_reads = self.category_reads.with_taxonomy_port(port);
        self
    }

    pub fn with_settings_providers(mut self, settings: ForumSettingsProviders) -> Self {
        self.category_reads = self.category_reads.with_settings_providers(settings);
        self
    }

    /// Expands public category roots after the complete inherited category
    /// audience decision and archive pruning have already shaped the owner tree.
    pub async fn expand_public_visible_subtrees(
        &self,
        storage: StorageScope,
        locale: &str,
        fallback_locale: Option<&str>,
        category_ids: &[Uuid],
    ) -> ForumResult<ForumSearchCategoryScope> {
        let requested_category_ids = normalize_requested_category_ids(category_ids)?;
        let tree = self
            .category_reads
            .tree_public_storefront_visible_with_locale_fallback(storage, locale, fallback_locale)
            .await?;
        expand_search_category_scope_from_visible_tree(&tree.roots, requested_category_ids)
    }

    /// Expands authenticated category roots through the exact request-bound
    /// audience context. Missing required owner facts fail closed in the
    /// canonical category audience read owner before IDs reach Search.
    pub async fn expand_authenticated_visible_subtrees(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        context: PortContext,
        fallback_locale: Option<&str>,
        category_ids: &[Uuid],
    ) -> ForumResult<ForumSearchCategoryScope> {
        if StorageScope::from_port(&context).ok() != Some(storage) {
            return Err(ForumError::Validation(
                "Forum Search category scope context storage does not match the request".into(),
            ));
        }
        let requested_category_ids = normalize_requested_category_ids(category_ids)?;
        let tree = self
            .category_reads
            .tree_authenticated_owner_visible_with_audience_context(
                storage,
                security,
                context,
                CategoryTreeQuery {
                    locale: None,
                    fallback_locale: fallback_locale.map(ToOwned::to_owned),
                },
            )
            .await?;
        expand_search_category_scope_from_visible_tree(&tree.roots, requested_category_ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn invalid_scope_and_oversized_roots_fail_before_owner_reads() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let service = ForumSearchCategoryAudienceScopeService::new(db);
        let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
        let user = Uuid::new_v4();
        let foreign = StorageScope::try_from(Uuid::new_v4()).unwrap();
        let context = foreign.port_context(
            rustok_api::PortActor::user(user.to_string()),
            "en",
            "search-scope-test",
        );
        assert!(matches!(
            service
                .expand_authenticated_visible_subtrees(
                    storage,
                    SecurityContext::from_permission_snapshot(
                        Some(user),
                        &[rustok_api::Permission::FORUM_CATEGORIES_LIST]
                    ),
                    context,
                    None,
                    &[]
                )
                .await,
            Err(ForumError::Validation(_))
        ));
        let roots = vec![
            Uuid::new_v4();
            super::super::category_search_scope::MAX_FORUM_SEARCH_CATEGORY_ROOTS + 1
        ];
        assert!(matches!(
            service
                .expand_public_visible_subtrees(storage, "en", None, &roots)
                .await,
            Err(ForumError::Validation(_))
        ));
    }
}
