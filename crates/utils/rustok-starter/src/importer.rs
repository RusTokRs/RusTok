#[cfg(feature = "mod-blog")]
use std::collections::HashMap;
#[cfg(any(feature = "mod-blog", feature = "mod-forum"))]
use std::sync::Arc;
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
    #[cfg(any(
        feature = "mod-blog",
        feature = "mod-forum",
        feature = "mod-pages",
        feature = "mod-navigation"
    ))]
    db: DatabaseConnection,
    #[cfg(feature = "mod-blog")]
    blog_taxonomy_port: Option<Arc<dyn rustok_blog::ports::taxonomy::BlogTaxonomyPort>>,
    #[cfg(feature = "mod-forum")]
    forum_taxonomy_port: Option<Arc<dyn rustok_forum::ForumTaxonomyPort>>,
    #[cfg(feature = "mod-forum")]
    forum_flex_runtime: Option<rustok_forum::ForumTopicFlexRuntime>,
    #[cfg(feature = "mod-pages")]
    pages_host: Option<rustok_api::HostRuntimeContext>,
    #[cfg(any(feature = "mod-blog", feature = "mod-forum", feature = "mod-pages"))]
    event_bus: TransactionalEventBus,
}

impl StarterEngine {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        #[cfg(not(any(
            feature = "mod-blog",
            feature = "mod-forum",
            feature = "mod-pages",
            feature = "mod-navigation"
        )))]
        drop(db);
        #[cfg(not(any(feature = "mod-blog", feature = "mod-forum", feature = "mod-pages")))]
        let _ = event_bus;
        Self {
            #[cfg(any(
                feature = "mod-blog",
                feature = "mod-forum",
                feature = "mod-pages",
                feature = "mod-navigation"
            ))]
            db,
            #[cfg(feature = "mod-blog")]
            blog_taxonomy_port: None,
            #[cfg(feature = "mod-forum")]
            forum_taxonomy_port: None,
            #[cfg(feature = "mod-forum")]
            forum_flex_runtime: None,
            #[cfg(feature = "mod-pages")]
            pages_host: None,
            #[cfg(any(feature = "mod-blog", feature = "mod-forum", feature = "mod-pages"))]
            event_bus,
        }
    }

    #[cfg(feature = "mod-blog")]
    pub fn with_blog_taxonomy_port(
        mut self,
        port: Arc<dyn rustok_blog::ports::taxonomy::BlogTaxonomyPort>,
    ) -> Self {
        self.blog_taxonomy_port = Some(port);
        self
    }

    #[cfg(feature = "mod-forum")]
    pub fn with_forum_taxonomy_port(
        mut self,
        port: Arc<dyn rustok_forum::ForumTaxonomyPort>,
    ) -> Self {
        self.forum_taxonomy_port = Some(port);
        self
    }

    #[cfg(feature = "mod-forum")]
    pub fn with_forum_flex_runtime(
        mut self,
        runtime: Option<rustok_forum::ForumTopicFlexRuntime>,
    ) -> Self {
        self.forum_flex_runtime = runtime;
        self
    }

    /// The importing host selects the same trusted Page Builder computation
    /// bindings for preflight and actual Pages publication.
    pub fn with_page_builder_host(self, host: &rustok_api::HostRuntimeContext) -> Self {
        #[cfg(feature = "mod-pages")]
        {
            let mut engine = self;
            engine.pages_host = Some(host.clone());
            engine
        }
        #[cfg(not(feature = "mod-pages"))]
        {
            let _ = host;
            self
        }
    }

    pub fn with_runtime_taxonomy_ports(self, _host: &rustok_api::HostRuntimeContext) -> Self {
        #[cfg(feature = "mod-forum")]
        let self_ = self.with_forum_flex_runtime(_host.shared_get());
        #[cfg(not(feature = "mod-forum"))]
        let self_ = self;

        #[cfg(feature = "mod-blog")]
        let engine = if let Some(port) =
            _host.shared_get::<Arc<dyn rustok_blog::ports::taxonomy::BlogTaxonomyPort>>()
        {
            self_.with_blog_taxonomy_port(port)
        } else {
            self_
        };
        #[cfg(not(feature = "mod-blog"))]
        let engine = self_;
        #[cfg(feature = "mod-forum")]
        let engine =
            if let Some(port) = _host.shared_get::<Arc<dyn rustok_forum::ForumTaxonomyPort>>() {
                engine.with_forum_taxonomy_port(port)
            } else {
                engine
            };
        engine
    }

    pub async fn import_enabled_defaults(
        &self,
        tenant_id: Uuid,
        security: &SecurityContext,
        enabled: &[String],
    ) -> StarterResult<(Vec<String>, StarterExecutionReport)> {
        let blueprint = crate::default_starter_for_enabled_modules(enabled);
        let eligible = blueprint.demo_owner_modules();
        let report = self
            .import_blueprint(tenant_id, security, &blueprint)
            .await?;
        Ok((eligible, report))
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

        if let Some(pages) = &blueprint.content.pages {
            let mut homepages = pages.iter().filter(|page| page.assign_as_homepage);
            if let Some(home) = homepages.next()
                && (!home.publish || homepages.next().is_some())
            {
                return Err(crate::error::StarterError::Validation(
                    "A blueprint may assign only one published site homepage".into(),
                ));
            }
        }

        if let Some(pages) = &blueprint.content.pages {
            let primary = rustok_api::TenantLocale::new(&blueprint.locale)
                .map_err(|error| crate::error::StarterError::Validation(error.to_string()))?
                .into_inner();
            for page in pages {
                for language in page.translations.keys() {
                    let normalized = rustok_api::TenantLocale::new(language)
                        .map_err(|error| crate::error::StarterError::Validation(error.to_string()))?
                        .into_inner();
                    if &normalized != language || normalized == primary {
                        return Err(crate::error::StarterError::Validation(
                            "Starter page translation locale must be canonical and distinct from the primary locale".into(),
                        ));
                    }
                }
            }
        }

        #[cfg(feature = "mod-pages")]
        let pages_service = rustok_pages::PageService::new(self.db.clone(), self.event_bus.clone())
            .with_module_settings(rustok_modules::DatabaseStaticModuleSettingsReader::new(
                self.db.clone(),
            ))
            .with_builder_computations_host(self.pages_host.as_ref())
            .with_scenario_release_host(self.pages_host.as_ref());

        // A malformed authored landing must be refused before even taxonomy
        // writes. The owner repeats its complete runtime publication gate later.
        #[cfg(feature = "mod-pages")]
        if let Some(pages) = &blueprint.content.pages {
            for page in pages.iter().filter(|page| page.publish) {
                pages_service.validate_static_publish_source(&page.body.document)?;
                for translation in page.translations.values() {
                    pages_service.validate_static_publish_source(&translation.body.document)?;
                }
            }
        }

        let start_time = Instant::now();
        #[cfg(any(
            feature = "mod-blog",
            feature = "mod-forum",
            feature = "mod-pages",
            feature = "mod-navigation"
        ))]
        let locale = &blueprint.locale;

        let mut report = StarterExecutionReport {
            tenant_id,
            blueprint_id: blueprint.id.clone(),
            ..Default::default()
        };

        let requires_author = blueprint
            .content
            .pages
            .as_ref()
            .is_some_and(|pages| !pages.is_empty())
            || blueprint
                .content
                .blog
                .as_ref()
                .is_some_and(|blog| !blog.posts.is_empty())
            || blueprint
                .content
                .forum
                .as_ref()
                .is_some_and(|forum| !forum.topics.is_empty());
        if requires_author && security.user_id.is_none_or(|id| id.is_nil()) {
            return Err(crate::error::StarterError::Validation(
                "Starter requires an existing author identity".into(),
            ));
        }
        #[cfg(any(
            feature = "mod-blog",
            feature = "mod-forum",
            feature = "mod-pages",
            feature = "mod-navigation"
        ))]
        let effective_security = security.clone();

        #[cfg(feature = "mod-blog")]
        if (blueprint.content.taxonomy.is_some() || blueprint.content.blog.is_some())
            && self
                .blog_taxonomy_port
                .as_ref()
                .is_none_or(|port| !port.is_available())
        {
            return Err(crate::error::StarterError::Validation(
                "Blog taxonomy provider is unavailable".into(),
            ));
        }
        #[cfg(feature = "mod-forum")]
        if blueprint.content.forum.is_some() && self.forum_taxonomy_port.is_none() {
            return Err(crate::error::StarterError::Validation(
                "Forum taxonomy provider is unavailable".into(),
            ));
        }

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
                self.blog_taxonomy_port.as_ref().cloned().ok_or_else(|| {
                    crate::error::StarterError::Validation(
                        "Blog taxonomy provider is unavailable".into(),
                    )
                })?,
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
                &pages_service,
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
                self.blog_taxonomy_port.as_ref().cloned().ok_or_else(|| {
                    crate::error::StarterError::Validation(
                        "Blog taxonomy provider is unavailable".into(),
                    )
                })?,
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
                &self.event_bus,
                tenant_id,
                &effective_security,
                &forum.categories,
                locale,
                self.forum_taxonomy_port.as_ref().cloned().ok_or_else(|| {
                    crate::error::StarterError::Validation(
                        "Forum taxonomy provider is unavailable".into(),
                    )
                })?,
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
                self.forum_taxonomy_port.as_ref().cloned().ok_or_else(|| {
                    crate::error::StarterError::Validation(
                        "Forum taxonomy provider is unavailable".into(),
                    )
                })?,
                self.forum_flex_runtime.clone(),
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
