//! Web routing overrides attached to Channel homepage profiles, not to mobile targets.
use std::collections::{BTreeMap, HashSet};

use rustok_api::{ChannelContext, TenantLocale};
use rustok_channel_ports::{
    ChannelShopLocaleRoute, ChannelShopRoutes, DEFAULT_BLOG_SEGMENT, DEFAULT_FORUM_SEGMENT,
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::entities::{channel, channel_target};
use crate::homepage_assignments::ChannelHomepages;
use crate::services::channel_service::normalize_target_value;
use crate::{ChannelError, ChannelResult, ChannelService, ChannelTargetType};

pub use rustok_channel_ports::{
    DEFAULT_SHOP_SEGMENT, LEGACY_SHOP_URLS_SETTING, MAX_ROUTE_LOCALES, normalize_section_segment,
    normalize_shop_segment,
};
const MAX_TARGET_ROUTING_OVERRIDES: usize = 128;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HomepageWebRouting {
    pub hide_locale_prefix: Option<bool>,
    pub shop_segments: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub blog_segments: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub forum_segments: BTreeMap<String, String>,
}

impl HomepageWebRouting {
    pub(crate) fn is_empty(&self) -> bool {
        self.hide_locale_prefix.is_none()
            && self.shop_segments.is_empty()
            && self.blog_segments.is_empty()
            && self.forum_segments.is_empty()
    }

    pub fn blog_segment(&self, locale: &str, site_locales: &[String]) -> String {
        resolved_segment(
            &self.blog_segments,
            locale,
            site_locales,
            DEFAULT_BLOG_SEGMENT,
        )
    }

    pub fn forum_segment(&self, locale: &str, site_locales: &[String]) -> String {
        resolved_segment(
            &self.forum_segments,
            locale,
            site_locales,
            DEFAULT_FORUM_SEGMENT,
        )
    }

    fn shop_segment(&self, locale: &str, site_locales: &[String]) -> String {
        resolved_segment(
            &self.shop_segments,
            locale,
            site_locales,
            DEFAULT_SHOP_SEGMENT,
        )
    }

    fn has_collision(&self, locale: &str, site_locales: &[String]) -> bool {
        let shop = self.shop_segment(locale, site_locales);
        let blog = self.blog_segment(locale, site_locales);
        let forum = self.forum_segment(locale, site_locales);
        shop == blog || shop == forum || blog == forum
    }

    fn exceeds_locale_limit(&self) -> bool {
        [
            &self.shop_segments,
            &self.blog_segments,
            &self.forum_segments,
        ]
        .into_iter()
        .any(|map| map.len() > MAX_ROUTE_LOCALES)
    }
}

fn resolved_segment(
    segments: &BTreeMap<String, String>,
    locale: &str,
    site_locales: &[String],
    default_segment: &str,
) -> String {
    segments
        .get(locale)
        .and_then(|segment| normalize_section_segment(segment, site_locales, default_segment))
        .unwrap_or_else(|| default_segment.to_owned())
}

fn apply_segment_edit(
    map: &mut BTreeMap<String, String>,
    locale: &str,
    value: Option<String>,
    site_locales: &[String],
    section: &str,
) -> ChannelResult<()> {
    if let Some(value) = value {
        if value.trim().is_empty() {
            map.remove(locale);
        } else {
            let segment =
                normalize_section_segment(&value, site_locales, section).ok_or_else(|| {
                    ChannelError::Validation(format!(
                        "The {section} address must be one available path segment"
                    ))
                })?;
            map.insert(locale.to_owned(), segment);
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct HomepageWebEdit {
    pub target_id: Option<Uuid>,
    pub expected_revision: i32,
    pub locale: String,
    pub segment: Option<String>,
    pub hide_locale_prefix: Option<bool>,
    /// None leaves the section unchanged; an empty string removes the override.
    pub blog_segment: Option<String>,
    pub forum_segment: Option<String>,
}

impl ChannelHomepages {
    /// Project the exact operator view for either a read snapshot or the
    /// existing native command result, without exposing the stored settings.
    pub fn project_homepage_web_workspace(
        &self,
        tenant_id: Uuid,
        request: &rustok_channel_ports::ChannelHomepageWebWorkspaceReadRequest,
    ) -> rustok_channel_ports::ChannelHomepageWebWorkspaceSnapshot {
        use rustok_channel_ports::{ChannelHomepageWebRoute, ChannelHomepageWebWorkspaceSnapshot};
        let explicit = self.explicit_web_routing(request.target_id);
        let inherited = request.target_id.map(|_| &self.web);
        let effective = self.effective_web_routing(request.target_id);
        let routes = request
            .locales
            .iter()
            .map(|locale| ChannelHomepageWebRoute {
                locale: locale.clone(),
                explicit_shop_segment: explicit
                    .and_then(|routing| routing.shop_segments.get(locale))
                    .cloned(),
                inherited_shop_segment: inherited
                    .and_then(|routing| routing.shop_segments.get(locale))
                    .and_then(|segment| normalize_shop_segment(segment, &request.locales))
                    .unwrap_or_else(|| DEFAULT_SHOP_SEGMENT.to_owned()),
                explicit_blog_segment: explicit
                    .and_then(|routing| routing.blog_segments.get(locale))
                    .cloned(),
                effective_blog_segment: effective.blog_segment(locale, &request.locales),
                explicit_forum_segment: explicit
                    .and_then(|routing| routing.forum_segments.get(locale))
                    .cloned(),
                effective_forum_segment: effective.forum_segment(locale, &request.locales),
            })
            .collect();
        ChannelHomepageWebWorkspaceSnapshot {
            tenant_id,
            channel_id: request.channel_id,
            target_id: request.target_id,
            revision: self.revision,
            hide_locale_prefix: explicit.and_then(|routing| routing.hide_locale_prefix),
            inherited_hide_locale_prefix: inherited.and_then(|routing| routing.hide_locale_prefix),
            routes,
        }
    }

    pub fn explicit_web_routing(&self, target: Option<Uuid>) -> Option<&HomepageWebRouting> {
        match target {
            None => Some(&self.web),
            Some(id) => self.web_targets.get(&id),
        }
    }

    pub fn effective_web_routing(&self, target: Option<Uuid>) -> HomepageWebRouting {
        let mut effective = self.web.clone();
        if let Some(target) = target.and_then(|id| self.web_targets.get(&id)) {
            if let Some(hide) = target.hide_locale_prefix {
                effective.hide_locale_prefix = Some(hide);
            }
            effective.shop_segments.extend(target.shop_segments.clone());
            effective.blog_segments.extend(target.blog_segments.clone());
            effective
                .forum_segments
                .extend(target.forum_segments.clone());
        }
        effective
    }
}

impl ChannelService {
    pub(crate) async fn homepage_web_workspace_snapshot(
        &self,
        tenant_id: Uuid,
        request: &rustok_channel_ports::ChannelHomepageWebWorkspaceReadRequest,
    ) -> ChannelResult<rustok_channel_ports::ChannelHomepageWebWorkspaceSnapshot> {
        let txn = self.begin_resolution_snapshot().await?;
        let channel =
            Self::ensure_channel_for_tenant_on(&txn, tenant_id, request.channel_id).await?;
        if !channel.is_active {
            return Err(ChannelError::InactiveChannel(request.channel_id));
        }
        let mut query = channel_target::Entity::find()
            .filter(channel_target::Column::TenantId.eq(tenant_id))
            .filter(channel_target::Column::ChannelId.eq(request.channel_id))
            .filter(channel_target::Column::TargetType.eq("web_domain"));
        if let Some(target_id) = request.target_id {
            query = query.filter(channel_target::Column::Id.eq(target_id));
        }
        if query.one(&txn).await?.is_none() {
            return Err(ChannelError::NotFound(
                request.target_id.unwrap_or(request.channel_id),
            ));
        }
        let locales = crate::homepage_assignments::homepage_policy_locales(&channel, None, None)?;
        if request.locales != locales {
            return Err(ChannelError::Conflict(
                "Channel language policy changed; reload the workspace".into(),
            ));
        }
        let profile = ChannelHomepages::from_channel_settings(&channel.settings)?;
        let snapshot = profile.project_homepage_web_workspace(tenant_id, request);
        txn.commit().await?;
        Ok(snapshot)
    }

    /// Every storefront route projection uses the same current Channel/target
    /// identity. Channel-only selections inherit; stale explicit targets do not.
    pub(crate) async fn storefront_homepage_web_routing(
        &self,
        tenant_id: Uuid,
        selected: &ChannelContext,
    ) -> ChannelResult<HomepageWebRouting> {
        let missing = || ChannelError::NotFound(selected.id);
        if selected.tenant_id != tenant_id || !selected.is_active {
            return Err(missing());
        }
        let txn = self.begin_resolution_snapshot().await?;
        let row = Self::ensure_channel_for_tenant_on(&txn, tenant_id, selected.id).await?;
        if !row.is_active || row.slug != selected.slug {
            return Err(missing());
        }
        let target = match (
            selected.target_type.as_deref(),
            selected.target_value.as_deref(),
        ) {
            (None, None) => None,
            (Some(kind), Some(value)) => {
                let kind = ChannelTargetType::parse(kind).ok_or_else(missing)?;
                let value = normalize_target_value(kind, value).ok_or_else(missing)?;
                let attached = channel_target::Entity::find()
                    .filter(channel_target::Column::TenantId.eq(tenant_id))
                    .filter(channel_target::Column::ChannelId.eq(selected.id))
                    .filter(channel_target::Column::TargetType.eq(kind.as_str()))
                    .filter(channel_target::Column::Value.eq(value))
                    .one(&txn)
                    .await?
                    .ok_or_else(missing)?;
                (kind == ChannelTargetType::WebDomain).then_some(attached.id)
            }
            _ => return Err(missing()),
        };
        let profile = ChannelHomepages::from_channel_settings(&row.settings)?;
        let routing = profile.effective_web_routing(target);
        txn.commit().await?;
        Ok(routing)
    }

    pub(crate) async fn read_shop_route_projection(
        &self,
        tenant_id: Uuid,
        selected: Option<&ChannelContext>,
        locales: &[String],
    ) -> ChannelResult<ChannelShopRoutes> {
        let routing = match selected {
            Some(channel) => {
                self.storefront_homepage_web_routing(tenant_id, channel)
                    .await?
            }
            None => {
                let any = channel::Entity::find()
                    .filter(channel::Column::TenantId.eq(tenant_id))
                    .select_only()
                    .column(channel::Column::Id)
                    .into_tuple::<Uuid>()
                    .one(&self.db)
                    .await?;
                if any.is_none() {
                    return Ok(ChannelShopRoutes::TenantWithoutChannels);
                }
                HomepageWebRouting::default()
            }
        };
        let mut seen = HashSet::new();
        Ok(ChannelShopRoutes::Resolved(
            locales
                .iter()
                .filter_map(|locale| TenantLocale::new(locale).ok())
                .map(TenantLocale::into_inner)
                .filter(|locale| seen.insert(locale.clone()))
                .map(|locale| ChannelShopLocaleRoute {
                    segment: routing.shop_segment(&locale, locales),
                    locale,
                })
                .collect(),
        ))
    }

    pub async fn set_homepage_web_routing(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        edit: HomepageWebEdit,
    ) -> ChannelResult<ChannelHomepages> {
        let txn = self.begin_write_tx(tenant_id).await?;
        match self
            .set_homepage_web_routing_in_tx(&txn, tenant_id, channel_id, edit, None)
            .await
        {
            Ok(profile) => {
                txn.commit().await?;
                Ok(profile)
            }
            Err(error) => {
                txn.rollback().await?;
                Err(error)
            }
        }
    }

    pub(crate) async fn set_homepage_web_routing_in_tx(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        channel_id: Uuid,
        edit: HomepageWebEdit,
        expected_locale_policy: Option<(i64, &[String])>,
    ) -> ChannelResult<ChannelHomepages> {
        let locale = TenantLocale::new(&edit.locale)
            .map_err(|_| ChannelError::Validation("invalid routing locale".into()))?
            .into_inner();
        if edit.expected_revision < 0 {
            return Err(ChannelError::Validation(
                "invalid routing edit scope".into(),
            ));
        }
        let row = Self::load_channel_for_write(txn, tenant_id, channel_id).await?;
        if !row.is_active {
            return Err(ChannelError::InactiveChannel(channel_id));
        }
        let site_locales = crate::homepage_assignments::homepage_policy_locales(
            &row,
            expected_locale_policy,
            Some(&locale),
        )?;
        let web_targets = Self::attached_homepage_web_targets(txn, tenant_id, channel_id).await?;
        if web_targets.is_empty() || edit.target_id.is_some_and(|id| !web_targets.contains(&id)) {
            // Match the former GraphQL preflight's NotFound semantics at the
            // authoritative write lock, including a concurrently removed target.
            return Err(ChannelError::NotFound(edit.target_id.unwrap_or(channel_id)));
        }
        let mut profile = ChannelHomepages::from_channel_settings(&row.settings)?;
        if profile.revision != edit.expected_revision {
            return Err(ChannelError::Conflict(
                "Homepage settings have changed".into(),
            ));
        }
        let previous = profile.clone();
        let routing = match edit.target_id {
            Some(id) => profile.web_targets.entry(id).or_default(),
            None => &mut profile.web,
        };
        routing.hide_locale_prefix = edit.hide_locale_prefix;
        apply_segment_edit(
            &mut routing.shop_segments,
            &locale,
            edit.segment,
            &site_locales,
            DEFAULT_SHOP_SEGMENT,
        )?;
        apply_segment_edit(
            &mut routing.blog_segments,
            &locale,
            edit.blog_segment,
            &site_locales,
            DEFAULT_BLOG_SEGMENT,
        )?;
        apply_segment_edit(
            &mut routing.forum_segments,
            &locale,
            edit.forum_segment,
            &site_locales,
            DEFAULT_FORUM_SEGMENT,
        )?;
        profile.retain_attached_web_targets(&web_targets);
        if profile.web_targets.len() > MAX_TARGET_ROUTING_OVERRIDES
            || std::iter::once(&profile.web)
                .chain(profile.web_targets.values())
                .any(HomepageWebRouting::exceeds_locale_limit)
        {
            return Err(ChannelError::Validation(
                "too many Web routing overrides".into(),
            ));
        }
        // A channel edit can change the inherited half of *every* target's effective
        // address pair, including parked section values. Never write an ambiguous profile.
        let collision = match edit.target_id {
            Some(id) => profile
                .effective_web_routing(Some(id))
                .has_collision(&locale, &site_locales),
            None => {
                profile.web.has_collision(&locale, &site_locales)
                    || profile.web_targets.keys().any(|&id| {
                        profile
                            .effective_web_routing(Some(id))
                            .has_collision(&locale, &site_locales)
                    })
            }
        };
        if collision {
            return Err(ChannelError::Validation(
                "Shop, Blog and Forum must have distinct addresses for each language and Web target".into(),
            ));
        }
        if profile != previous {
            self.persist_homepage_profile_on(txn, row, &mut profile)
                .await?;
        }
        Ok(profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_section_aliases_inherit_independently_and_cannot_take_reserved_roots() {
        let locales = ["en".to_owned(), "ru".to_owned()];
        let target = Uuid::from_u128(5);
        let mut profile = ChannelHomepages::default();
        profile
            .web
            .blog_segments
            .insert("en".into(), "stories".into());
        profile
            .web
            .forum_segments
            .insert("ru".into(), "club".into());
        profile
            .web_targets
            .entry(target)
            .or_default()
            .blog_segments
            .insert("en".into(), DEFAULT_BLOG_SEGMENT.into());

        let site = profile.effective_web_routing(Some(target));
        assert_eq!(site.blog_segment("en", &locales), "blog");
        assert_eq!(site.forum_segment("ru", &locales), "club");
        assert_eq!(profile.web.blog_segment("en", &locales), "stories");
        for reserved in ["forum", "shop", "ru", "account", "/two/parts"] {
            assert_eq!(
                normalize_section_segment(reserved, &locales, DEFAULT_BLOG_SEGMENT),
                None
            );
        }

        profile
            .web_targets
            .entry(target)
            .or_default()
            .shop_segments
            .insert("ru".into(), "club".into());
        assert!(!profile.web.has_collision("ru", &locales));
        assert!(
            profile
                .effective_web_routing(Some(target))
                .has_collision("ru", &locales)
        );
        assert!(
            !profile
                .effective_web_routing(Some(target))
                .has_collision("en", &locales)
        );
    }

    #[test]
    fn per_web_target_overrides_inherit_other_languages_and_false_is_explicit() {
        let web = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        let mut profile = ChannelHomepages::default();
        profile.web.hide_locale_prefix = Some(true);
        profile
            .web
            .shop_segments
            .insert("en".into(), "shopper".into());
        profile
            .web
            .shop_segments
            .insert("ru".into(), "magazin".into());
        profile.web_targets.insert(
            web,
            HomepageWebRouting {
                hide_locale_prefix: Some(false),
                shop_segments: [("en".into(), "shop".into())].into(),
                ..Default::default()
            },
        );
        let effective = profile.effective_web_routing(Some(web));
        assert_eq!(effective.hide_locale_prefix, Some(false));
        assert_eq!(effective.shop_segments["en"], "shop");
        assert_eq!(effective.shop_segments["ru"], "magazin");
        assert_eq!(profile.effective_web_routing(Some(other)), profile.web);
        assert!(
            ChannelHomepages::default()
                .effective_web_routing(Some(web))
                .is_empty()
        );
    }
}
