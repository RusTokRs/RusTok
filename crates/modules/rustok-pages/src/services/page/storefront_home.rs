/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use rustok_api::{
    HostRuntimeContext, PortActor, PortContext, PortError, SharedStaticModuleSettingsReader,
    StaticModuleSettingsSnapshot,
};
use rustok_channel_ports::{
    CHANNEL_HOMEPAGE_READ_CLAIM, ChannelHomepageAssignment, ChannelHomepageReadPort,
    ChannelHomepageSelection, ChannelHomepageSlot,
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait};
use serde_json::Value;
use uuid::Uuid;

use crate::entities::page_translation;
use crate::{
    PageBuilderArtifactService, PagesCacheReadRuntime, PagesError, PagesResult,
    PublishedLandingArtifact,
};

use super::{PageService, normalize_locale};

const STOREFRONT_HOME_PAGE_ID: &str = "storefront_home_page_id";
const STOREFRONT_CATEGORY_LAYOUT_PAGE_ID: &str = "storefront_category_layout_page_id";

/// Fixed storefront sections with independent root assignments in their owning modules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorefrontSection {
    Shop,
    Blog,
    Forum,
    ForumCategory,
    ForumTopic,
}

impl StorefrontSection {
    pub(crate) fn validate_layout(
        self,
        body_html: &str,
    ) -> Result<(), rustok_page_builder_ports::forum_layout::ForumLayoutIssue> {
        use rustok_page_builder_ports::forum_layout::ForumLayoutSurface;
        use rustok_page_builder_ports::forum_workspace_analysis::validate_forum_layout;

        let surface = match self {
            Self::Forum | Self::ForumCategory => ForumLayoutSurface::Listing,
            Self::ForumTopic => ForumLayoutSurface::Topic,
            Self::Shop | Self::Blog => return Ok(()),
        };
        validate_forum_layout(body_html, surface)
    }

    const fn homepage_slot(self) -> ChannelHomepageSlot {
        match self {
            Self::Shop => ChannelHomepageSlot::Shop,
            Self::Blog => ChannelHomepageSlot::Blog,
            Self::Forum => ChannelHomepageSlot::Forum,
            Self::ForumCategory => ChannelHomepageSlot::ForumCategory,
            Self::ForumTopic => ChannelHomepageSlot::ForumTopic,
        }
    }

    const fn legacy_setting(self) -> &'static str {
        match self {
            Self::ForumCategory => "storefront_category_layout_page_id",
            Self::ForumTopic => "storefront_topic_layout_page_id",
            _ => STOREFRONT_HOME_PAGE_ID,
        }
    }

    pub const fn module_slug(self) -> &'static str {
        match self {
            Self::Shop => "commerce",
            Self::Blog => "blog",
            Self::Forum | Self::ForumCategory | Self::ForumTopic => "forum",
        }
    }
}

/// Public homepage content; deliberately has no editor document or routing slug.
#[derive(Clone, Debug)]
pub struct PublishedHomePage {
    pub title: Option<String>,
    pub description: Option<String>,
    pub landing: PublishedLandingArtifact,
}

impl PageService {
    /// Select the host's Channel assignment and legacy module settings readers.
    /// Neither operation falls back to a private owner database.
    pub fn with_homepage_channel_host(mut self, host: Option<&HostRuntimeContext>) -> Self {
        self.homepage_channel =
            host.and_then(|host| host.shared_get::<std::sync::Arc<dyn ChannelHomepageReadPort>>());
        self.with_module_settings_host(host)
    }

    /// Read the configured home using an already-admitted tenant, locale and channel.
    /// Unassigned, retired or channel-hidden pages resolve to no custom home.
    pub async fn storefront_home(
        &self,
        tenant_id: Uuid,
        locale: &str,
        default_locale: &str,
        channel: Option<&ChannelHomepageSelection>,
    ) -> PagesResult<Option<PublishedHomePage>> {
        self.storefront_home_with_cache(tenant_id, locale, default_locale, channel, None)
            .await
    }

    pub(crate) async fn storefront_home_with_cache(
        &self,
        tenant_id: Uuid,
        locale: &str,
        default_locale: &str,
        channel: Option<&ChannelHomepageSelection>,
        cache: Option<PagesCacheReadRuntime>,
    ) -> PagesResult<Option<PublishedHomePage>> {
        let locale = normalize_locale(locale)?;
        let Some((page_id, allow_locale_fallback)) = self
            .storefront_assigned_page_id(
                tenant_id,
                &locale,
                channel,
                ChannelHomepageSlot::Site,
                "pages",
                STOREFRONT_HOME_PAGE_ID,
            )
            .await?
        else {
            return Ok(None);
        };
        let default_locale = normalize_locale(default_locale)?;
        let txn = self.db.begin().await?;
        let landing = PageBuilderArtifactService::new(self.db.clone())
            .with_cache(cache)
            .with_publication_locales(self.publication_locales.as_ref())
            .load_public_bound_artifact_in_tx(
                &txn,
                tenant_id,
                page_id,
                &locale,
                Some(&default_locale),
                channel.map(|selected| selected.slug.as_str()),
            )
            .await?;
        let Some(landing) = landing.filter(|entry| allow_locale_fallback || entry.locale == locale)
        else {
            txn.commit().await?;
            return Ok(None);
        };
        // Use the artifact's language, not the requested locale when publication fell back.
        let metadata = page_translation::Entity::find()
            .filter(page_translation::Column::TenantId.eq(tenant_id))
            .filter(page_translation::Column::PageId.eq(page_id))
            .filter(page_translation::Column::Locale.eq(landing.locale.as_str()))
            .one(&txn)
            .await?;
        txn.commit().await?;
        let (title, description) = metadata.map_or((None, None), |translation| {
            (
                translation
                    .meta_title
                    .and_then(nonblank)
                    .or_else(|| nonblank(translation.title)),
                translation.meta_description.and_then(nonblank),
            )
        });
        Ok(Some(PublishedHomePage {
            title,
            description,
            landing,
        }))
    }

    /// Read the optional published decoration shared by verified category pages.
    /// Product owns deciding whether a rendered catalog request is a category page.
    pub async fn storefront_category_layout(
        &self,
        tenant_id: Uuid,
        locale: &str,
        default_locale: &str,
        channel: Option<&ChannelHomepageSelection>,
    ) -> PagesResult<Option<PublishedLandingArtifact>> {
        self.storefront_category_layout_with_cache(tenant_id, locale, default_locale, channel, None)
            .await
    }

    pub(crate) async fn storefront_category_layout_with_cache(
        &self,
        tenant_id: Uuid,
        locale: &str,
        default_locale: &str,
        channel: Option<&ChannelHomepageSelection>,
        cache: Option<PagesCacheReadRuntime>,
    ) -> PagesResult<Option<PublishedLandingArtifact>> {
        let locale = normalize_locale(locale)?;
        let Some((page_id, allow_locale_fallback)) = self
            .storefront_assigned_page_id(
                tenant_id,
                &locale,
                channel,
                ChannelHomepageSlot::Category,
                "pages",
                STOREFRONT_CATEGORY_LAYOUT_PAGE_ID,
            )
            .await?
        else {
            return Ok(None);
        };
        self.storefront_assigned_landing(
            tenant_id,
            page_id,
            &locale,
            default_locale,
            channel.map(|selected| selected.slug.as_str()),
            allow_locale_fallback,
            cache,
        )
        .await
    }

    /// Read only the released Pages artifact assigned by the admitted section owner.
    pub async fn storefront_section_home(
        &self,
        tenant_id: Uuid,
        section: StorefrontSection,
        locale: &str,
        default_locale: &str,
        channel: Option<&ChannelHomepageSelection>,
    ) -> PagesResult<Option<PublishedLandingArtifact>> {
        self.storefront_section_home_with_cache(
            tenant_id,
            section,
            locale,
            default_locale,
            channel,
            None,
        )
        .await
    }

    pub(crate) async fn storefront_section_home_with_cache(
        &self,
        tenant_id: Uuid,
        section: StorefrontSection,
        locale: &str,
        default_locale: &str,
        channel: Option<&ChannelHomepageSelection>,
        cache: Option<PagesCacheReadRuntime>,
    ) -> PagesResult<Option<PublishedLandingArtifact>> {
        let locale = normalize_locale(locale)?;
        let Some((page_id, allow_locale_fallback)) = self
            .storefront_assigned_page_id(
                tenant_id,
                &locale,
                channel,
                section.homepage_slot(),
                section.module_slug(),
                section.legacy_setting(),
            )
            .await?
        else {
            return Ok(None);
        };
        let landing = self
            .storefront_assigned_landing(
                tenant_id,
                page_id,
                &locale,
                default_locale,
                channel.map(|selected| selected.slug.as_str()),
                allow_locale_fallback,
                cache,
            )
            .await?;

        // Channel owns the assignment, but its page can be republished, rolled
        // back or rebound independently. Validate the actual immutable snapshot,
        // including a permitted locale fallback, on every forum layout read.
        // An incompatible layout must not suppress the route-owned live forum.
        Ok(landing.filter(|entry| {
            let Err(issue) = section.validate_layout(&entry.body_html) else {
                return true;
            };
            tracing::debug!(
                %tenant_id,
                %page_id,
                section = ?section,
                locale = %entry.locale,
                %issue,
                "Ignoring incompatible published forum layout"
            );
            false
        }))
    }

    async fn storefront_assigned_landing(
        &self,
        tenant_id: Uuid,
        page_id: Uuid,
        locale: &str,
        default_locale: &str,
        channel_slug: Option<&str>,
        allow_locale_fallback: bool,
        cache: Option<PagesCacheReadRuntime>,
    ) -> PagesResult<Option<PublishedLandingArtifact>> {
        let locale = normalize_locale(locale)?;
        let default_locale = normalize_locale(default_locale)?;
        PageBuilderArtifactService::new(self.db.clone())
            .with_cache(cache)
            .with_publication_locales(self.publication_locales.as_ref())
            .load_public_bound_artifact_with_fallback(
                tenant_id,
                page_id,
                &locale,
                Some(&default_locale),
                channel_slug,
            )
            .await
            .map(|landing| landing.filter(|entry| allow_locale_fallback || entry.locale == locale))
    }

    async fn storefront_assigned_page_id(
        &self,
        tenant_id: Uuid,
        locale: &str,
        channel: Option<&ChannelHomepageSelection>,
        slot: ChannelHomepageSlot,
        legacy_module_slug: &str,
        legacy_setting: &str,
    ) -> PagesResult<Option<(Uuid, bool)>> {
        if let Some(policy) = &self.publication_locales {
            policy.verify_assignment(tenant_id, channel)?;
            if !policy.admits(locale) {
                return Ok(None);
            }
        }
        let unavailable = || PagesError::validation("Channel homepage assignments are unavailable");
        let owner = self.homepage_channel.as_ref().ok_or_else(unavailable)?;
        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::service("pages"),
            locale,
            Uuid::new_v4().to_string(),
        )
        .with_claim(CHANNEL_HOMEPAGE_READ_CLAIM)
        .with_deadline(std::time::Duration::from_secs(2));
        match owner
            .read_homepage(context, channel, slot)
            .await
            .map_err(|_| unavailable())?
        {
            ChannelHomepageAssignment::Assigned {
                page_id,
                allow_locale_fallback,
            } => {
                return Ok(Some((page_id, allow_locale_fallback)));
            }
            ChannelHomepageAssignment::TenantWithoutChannels if channel.is_none() => {}
            _ => return Ok(None),
        }
        // The owner explicitly confirmed the unscoped tenant has no Channel rows.
        let settings_unavailable =
            || PagesError::validation("Module homepage settings are unavailable");
        let Some(module) = read_homepage_module_settings(
            self.module_settings.as_ref(),
            tenant_id,
            legacy_module_slug,
        )
        .await
        .map_err(|_| settings_unavailable())?
        else {
            return Ok(None);
        };
        // The public snapshot projects grant denial to explicit disablement.
        if module.enabled == Some(false) {
            return Ok(None);
        }
        configured_storefront_page_id(&module.settings, legacy_setting)
            .map(|id| id.map(|id| (id, true)))
    }
}

pub(crate) fn selected_module_settings(
    host: Option<&HostRuntimeContext>,
) -> Option<SharedStaticModuleSettingsReader> {
    host.and_then(|host| {
        host.shared_get::<Option<SharedStaticModuleSettingsReader>>()
            .unwrap_or_else(|| host.shared_get::<SharedStaticModuleSettingsReader>())
    })
}

pub(crate) async fn read_homepage_module_settings(
    reader: Option<&SharedStaticModuleSettingsReader>,
    tenant_id: Uuid,
    module_slug: &str,
) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
    let unavailable = || {
        PortError::unavailable(
            "pages.homepage_settings_unavailable",
            "Module homepage settings are unavailable",
        )
    };
    let reader = reader.ok_or_else(unavailable)?;
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        reader.settings(tenant_id, module_slug),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    if result
        .as_ref()
        .is_some_and(|snapshot| !snapshot.settings.is_object())
    {
        return Err(unavailable());
    }
    Ok(result)
}

fn configured_storefront_page_id(settings: &Value, setting: &str) -> PagesResult<Option<Uuid>> {
    let invalid = || {
        PagesError::validation(format!(
            "Pages setting {setting} must be a non-nil page UUID"
        ))
    };
    let Some(value) = settings.get(setting) else {
        return Ok(None);
    };
    let value = value.as_str().ok_or_else(invalid)?.trim();
    if value.is_empty() {
        return Ok(None);
    }
    Uuid::parse_str(value)
        .ok()
        .filter(|id| !id.is_nil())
        .map(Some)
        .ok_or_else(invalid)
}

fn nonblank(value: String) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct HomepageOwner(Uuid, Uuid);

    #[async_trait::async_trait]
    impl ChannelHomepageReadPort for HomepageOwner {
        async fn read_homepage(
            &self,
            context: PortContext,
            selection: Option<&ChannelHomepageSelection>,
            slot: ChannelHomepageSlot,
        ) -> Result<ChannelHomepageAssignment, rustok_api::PortError> {
            assert_eq!(context.tenant_id, self.0.to_string());
            assert_eq!(context.locale, "fr");
            assert!(
                context
                    .claims
                    .iter()
                    .any(|claim| claim == CHANNEL_HOMEPAGE_READ_CLAIM)
            );
            assert_eq!(slot, ChannelHomepageSlot::Site);
            Ok(if selection.is_some_and(|channel| channel.slug == "web") {
                ChannelHomepageAssignment::Assigned {
                    page_id: self.1,
                    allow_locale_fallback: false,
                }
            } else {
                ChannelHomepageAssignment::TenantWithoutChannels
            })
        }
    }

    #[tokio::test]
    async fn homepage_pages_uses_the_selected_owner_without_channel_tables() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        let page = Uuid::new_v4();
        let owner: std::sync::Arc<dyn ChannelHomepageReadPort> =
            std::sync::Arc::new(HomepageOwner(tenant, page));
        let host = HostRuntimeContext::new(db.clone()).with_shared_value(owner);
        let pages = PageService::new(db, rustok_test_utils::mock_transactional_event_bus())
            .with_homepage_channel_host(Some(&host));
        let mut selection = ChannelHomepageSelection {
            id: Uuid::new_v4(),
            slug: "web".into(),
            web_domain: None,
        };
        assert_eq!(
            pages
                .storefront_assigned_page_id(
                    tenant,
                    "fr",
                    Some(&selection),
                    ChannelHomepageSlot::Site,
                    "pages",
                    STOREFRONT_HOME_PAGE_ID,
                )
                .await
                .unwrap(),
            Some((page, false))
        );
        selection.slug = "stale".into();
        // A misbehaving provider cannot force the legacy settings lookup on scoped requests.
        assert_eq!(
            pages
                .storefront_assigned_page_id(
                    tenant,
                    "fr",
                    Some(&selection),
                    ChannelHomepageSlot::Site,
                    "pages",
                    STOREFRONT_HOME_PAGE_ID,
                )
                .await
                .unwrap(),
            None
        );
    }

    struct HomepageSettings {
        tenant: Uuid,
        module_slug: &'static str,
        snapshot: Option<rustok_api::StaticModuleSettingsSnapshot>,
    }

    #[async_trait::async_trait]
    impl rustok_api::StaticModuleSettingsReader for HomepageSettings {
        async fn settings(
            &self,
            tenant_id: Uuid,
            module_slug: &str,
        ) -> Result<Option<rustok_api::StaticModuleSettingsSnapshot>, rustok_api::PortError>
        {
            assert_eq!(tenant_id, self.tenant);
            assert_eq!(module_slug, self.module_slug);
            Ok(self.snapshot.clone())
        }
    }

    #[tokio::test]
    async fn unscoped_homepage_uses_selected_settings_only_after_channel_admission() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        let page = Uuid::new_v4();
        let owner: std::sync::Arc<dyn ChannelHomepageReadPort> =
            std::sync::Arc::new(HomepageOwner(tenant, page));
        let host = HostRuntimeContext::new(db.clone()).with_shared_value(owner);
        for (snapshot, expected) in [
            (None, None),
            (
                Some(rustok_api::StaticModuleSettingsSnapshot {
                    enabled: None,
                    settings: serde_json::json!({"storefront_home_page_id": page}),
                }),
                Some((page, true)),
            ),
            (
                Some(rustok_api::StaticModuleSettingsSnapshot {
                    enabled: Some(false),
                    settings: serde_json::json!({"storefront_home_page_id": page}),
                }),
                None,
            ),
        ] {
            let reader = SharedStaticModuleSettingsReader(std::sync::Arc::new(HomepageSettings {
                tenant,
                module_slug: "pages",
                snapshot,
            }));
            let selected = host.clone().with_shared_value(reader.clone());
            let withheld = selected
                .clone()
                .with_shared_value(None::<SharedStaticModuleSettingsReader>);
            let service = PageService::new(
                db.clone(),
                rustok_test_utils::mock_transactional_event_bus(),
            );
            assert_eq!(
                service
                    .clone()
                    .with_homepage_channel_host(Some(&selected))
                    .storefront_assigned_page_id(
                        tenant,
                        "fr",
                        None,
                        ChannelHomepageSlot::Site,
                        "pages",
                        STOREFRONT_HOME_PAGE_ID
                    )
                    .await
                    .unwrap(),
                expected
            );
            for missing in [&host, &withheld] {
                assert!(
                    service
                        .clone()
                        .with_homepage_channel_host(Some(missing))
                        .storefront_assigned_page_id(
                            tenant,
                            "fr",
                            None,
                            ChannelHomepageSlot::Site,
                            "pages",
                            STOREFRONT_HOME_PAGE_ID
                        )
                        .await
                        .is_err()
                );
            }
        }
    }

    #[tokio::test]
    async fn web_defaults_reader_uses_exact_channel_scope_and_refuses_invalid_projection() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        let snapshot = StaticModuleSettingsSnapshot {
            enabled: None,
            settings: serde_json::json!({"hide_storefront_locale_prefix": true}),
        };
        let reader = SharedStaticModuleSettingsReader(std::sync::Arc::new(HomepageSettings {
            tenant,
            module_slug: "channel",
            snapshot: Some(snapshot.clone()),
        }));
        let host = HostRuntimeContext::new(db.clone()).with_shared_value(Some(reader));
        assert_eq!(
            read_homepage_module_settings(
                selected_module_settings(Some(&host)).as_ref(),
                tenant,
                "channel"
            )
            .await
            .unwrap(),
            Some(snapshot)
        );
        let malformed = SharedStaticModuleSettingsReader(std::sync::Arc::new(HomepageSettings {
            tenant,
            module_slug: "channel",
            snapshot: Some(StaticModuleSettingsSnapshot {
                enabled: Some(true),
                settings: serde_json::json!(["not an object"]),
            }),
        }));
        assert!(
            read_homepage_module_settings(Some(&malformed), tenant, "channel")
                .await
                .is_err()
        );
    }

    #[test]
    fn storefront_assignments_are_independent_exact_page_ids() {
        let home_id = Uuid::new_v4();
        let category_id = Uuid::new_v4();
        let settings = serde_json::json!({
            "storefront_home_page_id": home_id,
            "storefront_category_layout_page_id": category_id,
        });
        assert_eq!(
            configured_storefront_page_id(&settings, STOREFRONT_HOME_PAGE_ID).unwrap(),
            Some(home_id),
        );
        assert_eq!(
            configured_storefront_page_id(&settings, STOREFRONT_CATEGORY_LAYOUT_PAGE_ID).unwrap(),
            Some(category_id),
        );
        let home_only = serde_json::json!({ "storefront_home_page_id": home_id });
        assert_eq!(
            configured_storefront_page_id(&home_only, STOREFRONT_CATEGORY_LAYOUT_PAGE_ID).unwrap(),
            None,
        );
        let empty_layout = serde_json::json!({ "storefront_category_layout_page_id": "" });
        assert_eq!(
            configured_storefront_page_id(&empty_layout, STOREFRONT_CATEGORY_LAYOUT_PAGE_ID)
                .unwrap(),
            None,
        );
        for invalid in [
            serde_json::json!(Uuid::nil()),
            serde_json::json!("/pages/layout"),
            serde_json::json!(["home", "layout"]),
        ] {
            assert!(
                configured_storefront_page_id(
                    &serde_json::json!({ "storefront_category_layout_page_id": invalid }),
                    STOREFRONT_CATEGORY_LAYOUT_PAGE_ID,
                )
                .is_err()
            );
        }
    }
}
