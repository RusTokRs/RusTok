#[cfg(feature = "mod-blog")]
use std::collections::HashMap;
use std::time::Instant;

use sea_orm::DatabaseConnection;
use uuid::Uuid;

use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;

#[cfg(feature = "mod-navigation")]
use crate::drivers::import_navigation;
#[cfg(feature = "mod-pages")]
use crate::drivers::import_pages;
#[cfg(feature = "mod-blog")]
use crate::drivers::{import_blog_categories, import_blog_posts};
#[cfg(feature = "mod-forum")]
use crate::drivers::{import_forum_categories, import_forum_topics};
use crate::error::StarterResult;
use crate::model::{StarterBlueprint, StarterExecutionReport};

/// The canonical orchestrator for importing Starter Blueprints into a tenant workspace.
pub struct StarterEngine {
    db: DatabaseConnection,
    #[cfg(any(feature = "mod-blog", feature = "mod-forum", feature = "mod-pages"))]
    event_bus: TransactionalEventBus,
}

impl StarterEngine {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        #[cfg(not(any(feature = "mod-blog", feature = "mod-forum", feature = "mod-pages")))]
        let _ = event_bus;
        Self {
            db,
            #[cfg(any(feature = "mod-blog", feature = "mod-forum", feature = "mod-pages"))]
            event_bus,
        }
    }

    /// Imports a declarative blueprint in topological dependency order.
    pub async fn import_blueprint(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        blueprint: &StarterBlueprint,
    ) -> StarterResult<StarterExecutionReport> {
        #[cfg(not(feature = "mod-forum"))]
        if blueprint.content.forum.is_some() {
            return Err(crate::error::StarterError::ModuleNotInstalled("forum"));
        }

        // The current taxonomy section describes Blog categories, not a generic
        // Taxonomy importer. Reject an unavailable writer before any seed runs.
        #[cfg(not(feature = "mod-blog"))]
        if blueprint.content.blog.is_some() || blueprint.content.taxonomy.is_some() {
            return Err(crate::error::StarterError::ModuleNotInstalled("blog"));
        }

        #[cfg(not(feature = "mod-pages"))]
        if blueprint
            .content
            .pages
            .as_ref()
            .is_some_and(|pages| !pages.is_empty())
        {
            return Err(crate::error::StarterError::ModuleNotInstalled("pages"));
        }

        #[cfg(not(feature = "mod-navigation"))]
        if blueprint
            .content
            .navigation
            .as_ref()
            .is_some_and(|navigation| !navigation.menus.is_empty())
        {
            return Err(crate::error::StarterError::ModuleNotInstalled("navigation"));
        }

        let start_time = Instant::now();
        let locale = &blueprint.locale;

        let mut report = StarterExecutionReport {
            tenant_id,
            blueprint_id: blueprint.id.clone(),
            ..Default::default()
        };

        // Ensure security context has a valid author ID for blog posts, forum topics, and pages.
        // If security.user_id is None (e.g. system context in CLI/installer), generate a deterministic
        // bootstrap author ID for this tenant.
        let effective_security = if security.user_id.is_none() {
            let mut sec = security.clone();
            sec.user_id = Some(Uuid::from_u128(tenant_id.as_u128() ^ 0xa5a5_5a5a_3c3c_c3c3));
            sec
        } else {
            security.clone()
        };

        // 1. Taxonomy & Blog Categories
        #[cfg(feature = "mod-blog")]
        let mut blog_category_map = HashMap::new();
        #[cfg(feature = "mod-blog")]
        if let Some(taxonomy) = &blueprint.content.taxonomy {
            let (cat_map, created, skipped) = import_blog_categories(
                &self.db,
                &self.event_bus,
                tenant_id,
                &effective_security,
                &taxonomy.categories,
                locale,
            )
            .await?;
            blog_category_map = cat_map;
            report.blog_categories_created = created;
            report.skipped_existing += skipped;
        }

        // 2. Landing Pages (Fly / GrapesJS)
        #[cfg(feature = "mod-pages")]
        if let Some(pages) = &blueprint.content.pages {
            let (created, skipped) = import_pages(
                &self.db,
                &self.event_bus,
                tenant_id,
                &effective_security,
                pages,
                locale,
            )
            .await?;
            report.pages_created = created;
            report.skipped_existing += skipped;
        }

        // 3. Blog Posts
        #[cfg(feature = "mod-blog")]
        if let Some(blog) = &blueprint.content.blog {
            let (created, skipped) = import_blog_posts(
                &self.db,
                &self.event_bus,
                tenant_id,
                &effective_security,
                &blog.posts,
                &blog_category_map,
                locale,
            )
            .await?;
            report.blog_posts_created = created;
            report.skipped_existing += skipped;
        }

        // 4. Forum Categories & Topics
        #[cfg(feature = "mod-forum")]
        if let Some(forum) = &blueprint.content.forum {
            let (forum_cat_map, cat_created, cat_skipped) = import_forum_categories(
                &self.db,
                tenant_id,
                &effective_security,
                &forum.categories,
                locale,
            )
            .await?;
            report.forum_categories_created = cat_created;
            report.skipped_existing += cat_skipped;

            let (topics_created, replies_created, topic_skipped) = import_forum_topics(
                &self.db,
                &self.event_bus,
                tenant_id,
                &effective_security,
                &forum.topics,
                &forum_cat_map,
                locale,
            )
            .await?;
            report.forum_topics_created = topics_created;
            report.forum_replies_created = replies_created;
            report.skipped_existing += topic_skipped;
        }

        // 5. Navigation
        #[cfg(feature = "mod-navigation")]
        if let Some(navigation) = &blueprint.content.navigation {
            let (created, skipped) = import_navigation(
                &self.db,
                tenant_id,
                &effective_security,
                &navigation.menus,
                locale,
            )
            .await?;
            report.menus_created = created;
            report.skipped_existing += skipped;
        }

        report.duration_ms = start_time.elapsed().as_millis();
        tracing::info!(
            blueprint = %blueprint.id,
            duration_ms = report.duration_ms,
            pages = report.pages_created,
            blog_posts = report.blog_posts_created,
            forum_topics = report.forum_topics_created,
            "Starter blueprint imported successfully"
        );

        Ok(report)
    }
}
