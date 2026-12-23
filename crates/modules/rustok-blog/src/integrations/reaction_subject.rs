use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{HostRuntimeContext, PortContext, SharedStaticModuleSettingsReader};
use rustok_reactions_embedded::ReactionSubjectProviderFactory;
use rustok_reactions_ports::{
    ReactionCatalog, ReactionKey, ReactionProviderError, ReactionProviderResult,
    ReactionSelectionPolicy, ReactionSourceSlug, ReactionSubjectAuthorization, ReactionSubjectKind,
    ReactionSubjectProvider, ReactionSubjectRequest,
};
use sea_orm::DatabaseConnection;
use serde::Deserialize;

use crate::BlogPostStatus;
use crate::services::{is_post_visible_for_channel, load_post_subject_snapshot};

pub const BLOG_REACTION_SOURCE: &str = "blog";
pub const BLOG_POST_REACTION_KIND: &str = "post";
pub const BLOG_REACTION_V1_KEY: &str = "like";
#[cfg(test)]
pub const BLOG_USE_REACTIONS_SETTING: &str = "use_reactions";

#[derive(Debug, Deserialize, Default)]
struct BlogReactionSettings {
    #[serde(default)]
    use_reactions: bool,
}

#[derive(Clone, Default)]
pub struct BlogReactionSubjectProviderFactory;

impl ReactionSubjectProviderFactory for BlogReactionSubjectProviderFactory {
    fn source(&self) -> ReactionSourceSlug {
        blog_reaction_source()
    }

    fn build(
        &self,
        host: &HostRuntimeContext,
    ) -> ReactionProviderResult<Arc<dyn ReactionSubjectProvider>> {
        Ok(Arc::new(BlogReactionSubjectProvider::new(
            host.db_clone(),
            host.shared_get::<SharedStaticModuleSettingsReader>(),
        )))
    }
}

#[derive(Clone)]
struct BlogReactionSubjectProvider {
    db: DatabaseConnection,
    settings_reader: Option<SharedStaticModuleSettingsReader>,
}

impl BlogReactionSubjectProvider {
    fn new(
        db: DatabaseConnection,
        settings_reader: Option<SharedStaticModuleSettingsReader>,
    ) -> Self {
        Self {
            db,
            settings_reader,
        }
    }

    async fn authorize_post(
        &self,
        context: &PortContext,
        request: &ReactionSubjectRequest,
    ) -> ReactionProviderResult<ReactionSubjectAuthorization> {
        let subject = &request.subject;
        let Some(settings_reader) = self.settings_reader.as_ref() else {
            return Err(ReactionProviderError::CapabilityUnavailable { retryable: false });
        };
        let Some(snapshot) = settings_reader
            .settings(subject.tenant_id(), "blog")
            .await
            .map_err(|_| ReactionProviderError::CapabilityUnavailable { retryable: true })?
        else {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        };
        if snapshot.enabled != Some(true) {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        }
        let settings = serde_json::from_value::<BlogReactionSettings>(snapshot.settings)
            .map_err(|_| ReactionProviderError::Internal { retryable: false })?;
        if !settings.use_reactions {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        }

        let Some(snapshot) =
            load_post_subject_snapshot(&self.db, subject.tenant_id(), subject.subject_id())
                .await
                .map_err(owner_read_error)?
        else {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        };

        if snapshot.status != BlogPostStatus::Published
            || !is_post_visible_for_channel(&snapshot.channel_slugs, context.channel.as_deref())
        {
            return Ok(ReactionSubjectAuthorization::Unavailable);
        }

        let current_revision = blog_post_revision(snapshot.version)?;
        if subject.subject_revision() != current_revision {
            return Err(ReactionProviderError::Conflict);
        }

        Ok(ReactionSubjectAuthorization::Allowed {
            canonical_subject: subject.clone(),
            catalog: blog_reaction_catalog_v1()?,
        })
    }
}

#[async_trait]
impl ReactionSubjectProvider for BlogReactionSubjectProvider {
    fn source(&self) -> ReactionSourceSlug {
        blog_reaction_source()
    }

    fn display_name(&self) -> &'static str {
        "Blog"
    }

    fn supported_kinds(&self) -> Vec<ReactionSubjectKind> {
        vec![blog_post_reaction_kind()]
    }

    fn deletion_bindings(&self) -> Vec<rustok_reactions_ports::ReactionSubjectDeletionBinding> {
        vec![rustok_reactions_ports::ReactionSubjectDeletionBinding {
            source: blog_reaction_source(),
            kind: blog_post_reaction_kind(),
            target_type: "blog_post".to_string(),
        }]
    }

    async fn authorize(
        &self,
        context: PortContext,
        request: ReactionSubjectRequest,
    ) -> ReactionProviderResult<ReactionSubjectAuthorization> {
        request
            .validate()
            .map_err(|_| ReactionProviderError::InvalidRequest)?;
        let tenant_id = uuid::Uuid::parse_str(&context.tenant_id)
            .map_err(|_| ReactionProviderError::InvalidRequest)?;
        if tenant_id != request.subject.tenant_id()
            || request.subject.source().as_str() != BLOG_REACTION_SOURCE
        {
            return Err(ReactionProviderError::InvalidRequest);
        }

        match request.subject.kind().as_str() {
            BLOG_POST_REACTION_KIND => self.authorize_post(&context, &request).await,
            _ => Err(ReactionProviderError::InvalidRequest),
        }
    }
}

fn blog_post_revision(version: i32) -> ReactionProviderResult<u64> {
    u64::try_from(version)
        .ok()
        .filter(|revision| *revision > 0)
        .ok_or(ReactionProviderError::Internal { retryable: false })
}

fn blog_reaction_catalog_v1() -> ReactionProviderResult<ReactionCatalog> {
    ReactionCatalog::try_new(
        ReactionSelectionPolicy::Single,
        vec![
            ReactionKey::new(BLOG_REACTION_V1_KEY)
                .map_err(|_| ReactionProviderError::Internal { retryable: false })?,
        ],
    )
    .map_err(|_| ReactionProviderError::Internal { retryable: false })
}

fn blog_reaction_source() -> ReactionSourceSlug {
    // INVARIANT: BLOG_REACTION_SOURCE is a compile-time static slug conforming to ReactionSourceSlug format.
    ReactionSourceSlug::new(BLOG_REACTION_SOURCE)
        .expect("Blog reaction source constant must remain valid")
}

fn blog_post_reaction_kind() -> ReactionSubjectKind {
    // INVARIANT: BLOG_POST_REACTION_KIND is a compile-time static slug conforming to ReactionSubjectKind format.
    ReactionSubjectKind::new(BLOG_POST_REACTION_KIND)
        .expect("Blog post reaction kind constant must remain valid")
}

fn owner_read_error(error: crate::BlogError) -> ReactionProviderError {
    // Database failures may recover on retry; persisted-state invariants must
    // fail closed instead of being reported as transient provider outages.
    ReactionProviderError::Internal {
        retryable: matches!(error, crate::BlogError::Database(_)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Settings {
        enabled: Option<bool>,
        use_reactions: bool,
    }

    #[async_trait]
    impl rustok_api::StaticModuleSettingsReader for Settings {
        async fn settings(
            &self,
            _: uuid::Uuid,
            module: &str,
        ) -> Result<Option<rustok_api::StaticModuleSettingsSnapshot>, rustok_api::PortError>
        {
            assert_eq!(module, "blog");
            Ok(Some(rustok_api::StaticModuleSettingsSnapshot {
                enabled: self.enabled,
                settings: serde_json::json!({ "use_reactions": self.use_reactions }),
            }))
        }
    }

    #[tokio::test]
    async fn selected_provider_observes_tenant_lifecycle_channel_and_exact_revision() {
        use crate::entities::{blog_post, blog_post_channel_visibility};
        use rustok_api::PortActor;
        use rustok_reactions_ports::{ReactionSubjectAccess, ReactionSubjectRef};
        use sea_orm::{
            ActiveModelTrait, ActiveValue::Set, ConnectionTrait, Database, DatabaseBackend, Schema,
        };
        use uuid::Uuid;
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let schema = Schema::new(DatabaseBackend::Sqlite);
        db.execute_raw(
            DatabaseBackend::Sqlite.build(&schema.create_table_from_entity(blog_post::Entity)),
        )
        .await
        .unwrap();
        db.execute_raw(
            DatabaseBackend::Sqlite
                .build(&schema.create_table_from_entity(blog_post_channel_visibility::Entity)),
        )
        .await
        .unwrap();
        let tenant = Uuid::new_v4();
        let post_id = Uuid::new_v4();
        let now: chrono::DateTime<chrono::FixedOffset> = chrono::Utc::now().into();
        let post = blog_post::ActiveModel {
            id: Set(post_id),
            tenant_id: Set(tenant),
            author_id: Set(Uuid::new_v4()),
            category_id: Set(None),
            status: Set("published".into()),
            slug: Set("post".into()),
            metadata: Set(serde_json::json!({})),
            featured_image_url: Set(None),
            published_at: Set(Some(now)),
            created_at: Set(now),
            updated_at: Set(now),
            archived_at: Set(None),
            scheduled_at: Set(None),
            is_pinned: Set(false),
            pinned_at: Set(None),
            comment_count: Set(0),
            comment_projection_revision: Set(0),
            version: Set(3),
        }
        .insert(&db)
        .await
        .unwrap();
        blog_post_channel_visibility::ActiveModel {
            id: Set(Uuid::new_v4()),
            post_id: Set(post_id),
            tenant_id: Set(tenant),
            channel_slug: Set("editorial".into()),
            created_at: Set(now),
        }
        .insert(&db)
        .await
        .unwrap();

        let settings = SharedStaticModuleSettingsReader(Arc::new(Settings {
            enabled: Some(true),
            use_reactions: true,
        }));
        let host = HostRuntimeContext::new(db.clone()).with_shared_value(settings);
        let provider = BlogReactionSubjectProviderFactory.build(&host).unwrap();
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::service("test"),
            "en",
            "blog-reactions",
        )
        .with_channel("editorial");
        let request = |revision| ReactionSubjectRequest {
            subject: ReactionSubjectRef::new(
                tenant,
                blog_reaction_source(),
                blog_post_reaction_kind(),
                post_id,
                revision,
            )
            .unwrap(),
            access: ReactionSubjectAccess::Read { actor_id: None },
        };
        let allowed = provider
            .authorize(context.clone(), request(3))
            .await
            .unwrap();
        assert!(matches!(
            allowed,
            ReactionSubjectAuthorization::Allowed { .. }
        ));
        assert!(allowed.validate_for(&request(3)).is_ok());
        assert_eq!(
            provider.authorize(context.clone(), request(2)).await,
            Err(ReactionProviderError::Conflict)
        );
        assert_eq!(
            provider
                .authorize(context.clone().with_channel("other"), request(2))
                .await
                .unwrap(),
            ReactionSubjectAuthorization::Unavailable
        );
        let wrong_tenant = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::service("test"),
            "en",
            "blog-reactions",
        );
        assert_eq!(
            provider.authorize(wrong_tenant, request(3)).await,
            Err(ReactionProviderError::InvalidRequest)
        );
        let mut draft: blog_post::ActiveModel = post.into();
        draft.status = Set("draft".into());
        draft.update(&db).await.unwrap();
        assert_eq!(
            provider
                .authorize(context.clone(), request(2))
                .await
                .unwrap(),
            ReactionSubjectAuthorization::Unavailable
        );

        for (enabled, use_reactions) in [(Some(false), true), (Some(true), false), (None, true)] {
            let provider = BlogReactionSubjectProviderFactory
                .build(&HostRuntimeContext::new(db.clone()).with_shared_value(
                    SharedStaticModuleSettingsReader(Arc::new(Settings {
                        enabled,
                        use_reactions,
                    })),
                ))
                .unwrap();
            assert_eq!(
                provider
                    .authorize(context.clone(), request(3))
                    .await
                    .unwrap(),
                ReactionSubjectAuthorization::Unavailable
            );
        }
        let unavailable = BlogReactionSubjectProviderFactory
            .build(&HostRuntimeContext::new(db))
            .unwrap();
        assert_eq!(
            unavailable.authorize(context, request(3)).await,
            Err(ReactionProviderError::CapabilityUnavailable { retryable: false })
        );
    }

    #[test]
    fn blog_setting_uses_canonical_key() {
        assert_eq!(BLOG_USE_REACTIONS_SETTING, "use_reactions");
    }

    #[test]
    fn blog_catalog_is_single_like() {
        let catalog = blog_reaction_catalog_v1().expect("fixed catalog should be valid");
        assert_eq!(catalog.selection(), ReactionSelectionPolicy::Single);
        assert_eq!(catalog.keys().len(), 1);
        assert_eq!(catalog.keys()[0].as_str(), BLOG_REACTION_V1_KEY);
    }

    #[test]
    fn blog_post_deletion_binding_matches_the_owner_target() {
        let source = blog_reaction_source();
        let kind = blog_post_reaction_kind();
        assert_eq!(source.as_str(), BLOG_REACTION_SOURCE);
        assert_eq!(kind.as_str(), BLOG_POST_REACTION_KIND);
    }

    #[test]
    fn blog_post_revision_requires_positive_owner_version() {
        assert_eq!(blog_post_revision(1).expect("initial version"), 1);
        assert_eq!(blog_post_revision(42).expect("advanced version"), 42);
        assert!(blog_post_revision(0).is_err());
        assert!(blog_post_revision(-1).is_err());
    }
}
