//! Web routing overrides attached to Channel homepage profiles, not to mobile targets.
use std::collections::BTreeMap;

use rustok_api::{ChannelContext, TenantLocale};
use rustok_core::tenant_validation::TenantIdentifierValidator;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set, TransactionTrait};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{ChannelError, ChannelResult, ChannelService, ChannelTargetType};
use crate::entities::{channel, channel_target};
use crate::homepage_assignments::ChannelHomepages;

pub const DEFAULT_SHOP_SEGMENT: &str = "shop";
pub const LEGACY_SHOP_URLS_SETTING: &str = "storefront_shop_urls";
pub const MAX_ROUTE_LOCALES: usize = 128;
const MAX_TARGET_ROUTING_OVERRIDES: usize = 128;

const RESERVED_SEGMENTS: &[&str] = &[
    "account", "admin", "api", "assets", "blog", "brands", "cart", "checkout",
    "forum", "forms", "graphql", "messages", "modules", "notifications", "orders",
    "pages", "pricing", "products", "profiles", "richtext", "search",
];

/// Single safe relative segment. Its locale prefix and origin are host-owned.
pub fn normalize_shop_segment(value: &str, site_locales: &[String]) -> Option<String> {
    let trimmed = value.trim();
    let candidate = trimmed.strip_prefix('/').unwrap_or(trimmed);
    let segment = TenantIdentifierValidator::validate_slug(candidate).ok()?;
    if !candidate.eq_ignore_ascii_case(&segment)
        || segment.ends_with('-')
        || segment.contains("--")
        || RESERVED_SEGMENTS.contains(&segment.as_str())
        || site_locales.iter().any(|locale| locale.eq_ignore_ascii_case(&segment))
    {
        return None;
    }
    Some(segment)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HomepageWebRouting {
    pub hide_locale_prefix: Option<bool>,
    pub shop_segments: BTreeMap<String, String>,
}

impl HomepageWebRouting {
    pub(crate) fn is_empty(&self) -> bool {
        self.hide_locale_prefix.is_none() && self.shop_segments.is_empty()
    }
}

#[derive(Clone, Debug)]
pub struct HomepageWebEdit {
    pub target_id: Option<Uuid>,
    pub expected_revision: i32,
    pub locale: String,
    pub segment: Option<String>,
    pub hide_locale_prefix: Option<bool>,
    /// An admitted mutator may update prefix visibility even when Shop is disabled.
    pub edit_shop_segment: bool,
    pub site_locales: Vec<String>,
}

impl ChannelHomepages {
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
        }
        effective
    }
}

impl ChannelService {
    /// Only a verified Web target can override its channel's routing defaults.
    /// Reads the current owner row rather than a cached settings snapshot.
    pub async fn storefront_homepage_web_routing(
        &self, tenant_id: Uuid, selected: &ChannelContext,
    ) -> ChannelResult<HomepageWebRouting> {
        if selected.tenant_id != tenant_id || !selected.is_active {
            return Err(ChannelError::NotFound(selected.id));
        }
        let row = self.ensure_channel_for_tenant(tenant_id, selected.id).await?;
        if !row.is_active || row.slug != selected.slug {
            return Err(ChannelError::NotFound(selected.id));
        }
        let profile = ChannelHomepages::from_channel_settings(&row.settings)?;
        let target = if selected.target_type.as_deref() == Some("web_domain") {
            if let Some(domain) = selected.target_value.as_deref()
                .and_then(|value| ChannelTargetType::WebDomain.normalize_value(value))
            {
                channel_target::Entity::find()
                    .filter(channel_target::Column::TenantId.eq(tenant_id))
                    .filter(channel_target::Column::ChannelId.eq(selected.id))
                    .filter(channel_target::Column::TargetType.eq("web_domain"))
                    .filter(channel_target::Column::Value.eq(domain))
                    .one(&self.db).await?.map(|row| row.id)
            } else {
                None
            }
        } else {
            None
        };
        Ok(profile.effective_web_routing(target))
    }

    pub async fn set_homepage_web_routing(
        &self, tenant_id: Uuid, channel_id: Uuid, edit: HomepageWebEdit,
    ) -> ChannelResult<ChannelHomepages> {
        let locale = TenantLocale::new(&edit.locale)
            .map_err(|_| ChannelError::Validation("invalid routing locale".into()))?
            .into_inner();
        if edit.expected_revision < 0 || !edit.site_locales.contains(&locale) {
            return Err(ChannelError::Validation("invalid routing edit scope".into()));
        }
        let segment = if edit.edit_shop_segment {
            edit.segment.as_deref().map(str::trim).filter(|part| !part.is_empty())
                .map(|part| normalize_shop_segment(part, &edit.site_locales)
                    .ok_or_else(|| ChannelError::Validation("Shop address must be one available path segment".into())))
                .transpose()?
        } else {
            None
        };
        let txn = self.begin_write_tx(tenant_id).await?;
        let row = Self::load_channel_for_write(&txn, tenant_id, channel_id).await?;
        if !row.is_active {
            return Err(ChannelError::InactiveChannel(channel_id));
        }
        let target = channel_target::Entity::find()
            .filter(channel_target::Column::TenantId.eq(tenant_id))
            .filter(channel_target::Column::ChannelId.eq(channel_id))
            .filter(channel_target::Column::TargetType.eq("web_domain"));
        let target = match edit.target_id {
            Some(id) => target.filter(channel_target::Column::Id.eq(id)),
            None => target,
        };
        if target.one(&txn).await?.is_none() {
            return Err(ChannelError::Validation("Web routing requires an attached Web target".into()));
        }
        let mut profile = ChannelHomepages::from_channel_settings(&row.settings)?;
        if profile.revision != edit.expected_revision {
            return Err(ChannelError::Conflict("Homepage settings have changed".into()));
        }
        let previous = profile.clone();
        let routing = match edit.target_id {
            Some(id) => profile.web_targets.entry(id).or_default(),
            None => &mut profile.web,
        };
        routing.hide_locale_prefix = edit.hide_locale_prefix;
        if edit.edit_shop_segment {
            match segment {
                Some(segment) => { routing.shop_segments.insert(locale, segment); }
                None => { routing.shop_segments.remove(&locale); }
            }
        }
        profile.web_targets.retain(|_, routing| !routing.is_empty());
        if profile.web_targets.len() > MAX_TARGET_ROUTING_OVERRIDES
            || std::iter::once(&profile.web).chain(profile.web_targets.values())
                .any(|routing| routing.shop_segments.len() > MAX_ROUTE_LOCALES)
        {
            return Err(ChannelError::Validation("too many Web routing overrides".into()));
        }
        if profile != previous {
            profile.revision = profile.revision.checked_add(1)
                .ok_or_else(|| ChannelError::Conflict("homepage revision limit reached".into()))?;
            let settings = profile.clone().into_settings(row.settings.clone())?;
            let mut active: channel::ActiveModel = row.into();
            active.settings = Set(settings);
            active.updated_at = Set(chrono::Utc::now().into());
            active.update(&txn).await?;
            self.publish_index_refresh(&txn, tenant_id, channel_id, false).await?;
        }
        txn.commit().await?;
        Ok(profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_web_target_overrides_inherit_other_languages_and_false_is_explicit() {
        let web = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        let mut profile = ChannelHomepages::default();
        profile.web.hide_locale_prefix = Some(true);
        profile.web.shop_segments.insert("en".into(), "shopper".into());
        profile.web.shop_segments.insert("ru".into(), "magazin".into());
        profile.web_targets.insert(web, HomepageWebRouting {
            hide_locale_prefix: Some(false),
            shop_segments: [("en".into(), "shop".into())].into(),
        });
        let effective = profile.effective_web_routing(Some(web));
        assert_eq!(effective.hide_locale_prefix, Some(false));
        assert_eq!(effective.shop_segments["en"], "shop");
        assert_eq!(effective.shop_segments["ru"], "magazin");
        assert_eq!(profile.effective_web_routing(Some(other)), profile.web);
        assert!(ChannelHomepages::default().effective_web_routing(Some(web)).is_empty());
    }
}
