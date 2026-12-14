//! Channel-owned channel/target landing assignments. Pages owns the linked publication.
use std::collections::BTreeMap;

use rustok_api::TenantLocale;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{ChannelError, ChannelResult, ChannelService, ChannelTargetType};
use crate::entities::channel_target;

pub const HOMEPAGE_ASSIGNMENTS_KEY: &str = "pages_homepage_assignments";

pub const SECTIONS: [&str; 5] = ["site", "shop", "blog", "forum", "category"];
const MAX_ASSIGNMENTS: usize = 2_048;

pub type LocaleHomepages = BTreeMap<String, BTreeMap<String, Option<Uuid>>>;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChannelHomepages {
    pub revision: i32,
    pub shared: LocaleHomepages,
    pub targets: BTreeMap<Uuid, LocaleHomepages>,
    #[serde(skip_serializing_if = "crate::homepage_web_routing::HomepageWebRouting::is_empty")]
    pub web: crate::homepage_web_routing::HomepageWebRouting,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub web_targets: BTreeMap<Uuid, crate::homepage_web_routing::HomepageWebRouting>,

    /// One-time copy of pre-channel defaults; never read from another channel.
    pub legacy: BTreeMap<String, Uuid>,
}

impl ChannelHomepages {
    pub fn from_channel_settings(settings: &Value) -> ChannelResult<Self> {
        match settings.get(HOMEPAGE_ASSIGNMENTS_KEY) {
            Some(value) => Ok(serde_json::from_value(value.clone())?),
            None => Ok(Self::default()),
        }
    }

    pub fn explicit(&self, target: Option<Uuid>, locale: &str, section: &str) -> Option<Uuid> {
        self.entries(target)?.get(locale)?.get(section).copied().flatten()
    }

    fn entries(&self, target: Option<Uuid>) -> Option<&LocaleHomepages> {
        match target {
            Some(target) => self.targets.get(&target),
            None => Some(&self.shared),
        }
    }

    pub fn effective(&self, target: Option<Uuid>, locale: &str, section: &str) -> Option<Uuid> {
        self.explicit(target, locale, section).or_else(|| {
            self.shared
                .get(locale)
                .and_then(|row| row.get(section).copied())
                .unwrap_or_else(|| self.legacy.get(section).copied())
        })
    }

    pub fn into_settings(self, mut settings: Value) -> ChannelResult<Value> {
        let object = settings.as_object_mut().ok_or_else(|| {
            ChannelError::Validation("channel settings must be a JSON object".into())
        })?;
        object.insert(HOMEPAGE_ASSIGNMENTS_KEY.to_owned(), serde_json::to_value(self)?);
        Ok(settings)
    }
}

#[derive(Debug, Clone)]
pub struct HomepageEdit {
    pub target_id: Option<Uuid>,
    pub expected_revision: i32,
    pub locale: String,
    pub section: String,
    pub page_id: Option<Uuid>,
}

impl ChannelService {
    pub async fn homepage_targets(
        &self,
        tenant_id: Uuid,
        channel_ids: &[Uuid],
    ) -> ChannelResult<Vec<channel_target::Model>> {
        if channel_ids.is_empty() {
            return Ok(Vec::new());
        }
        Ok(channel_target::Entity::find()
            .filter(channel_target::Column::TenantId.eq(tenant_id))
            .filter(channel_target::Column::ChannelId.is_in(channel_ids.iter().copied()))
            .order_by_asc(channel_target::Column::CreatedAt)
            .order_by_asc(channel_target::Column::Id)
            .all(&self.db)
            .await?)
    }

    /// Mutate only the dedicated profile under the Channel owner lock, never replace
    /// unrelated channel settings or authorize through a target supplied by another channel.
    pub async fn set_homepage_assignment(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        edit: HomepageEdit,
    ) -> ChannelResult<ChannelHomepages> {
        let locale = TenantLocale::new(&edit.locale)
            .map_err(|_| ChannelError::Validation("invalid homepage locale".into()))?
            .into_inner();
        if !SECTIONS.contains(&edit.section.as_str())
            || edit.page_id.is_some_and(|page| page.is_nil())
            || edit.expected_revision < 0
        {
            return Err(ChannelError::Validation("invalid homepage assignment".into()));
        }
        let txn = self.begin_write_tx(tenant_id).await?;
        let row = Self::load_channel_for_write(&txn, tenant_id, channel_id).await?;
        if !row.is_active {
            return Err(ChannelError::InactiveChannel(channel_id));
        }
        if let Some(target_id) = edit.target_id {
            let target = channel_target::Entity::find_by_id(target_id)
                .filter(channel_target::Column::TenantId.eq(tenant_id))
                .filter(channel_target::Column::ChannelId.eq(channel_id))
                .one(&txn)
                .await?
                .ok_or(ChannelError::NotFound(target_id))?;
            if ChannelTargetType::parse(&target.target_type) != Some(ChannelTargetType::WebDomain) {
                return Err(ChannelError::Validation("this target does not publish Pages".into()));
            }
        }
        let mut profile = ChannelHomepages::from_channel_settings(&row.settings)?;
        if profile.revision != edit.expected_revision {
            return Err(ChannelError::Conflict("Homepage assignments have changed".into()));
        }
        let previous = profile.clone();
        if let Some(target_id) = edit.target_id {
            if let Some(page_id) = edit.page_id {
                profile.targets.entry(target_id).or_default()
                    .entry(locale).or_default().insert(edit.section, Some(page_id));
            } else if let Some(target) = profile.targets.get_mut(&target_id) {
                if let Some(row) = target.get_mut(&locale) {
                    row.remove(&edit.section);
                }
                target.retain(|_, row| !row.is_empty());
                profile.targets.retain(|_, target| !target.is_empty());
            }
        } else if edit.page_id.is_some() || profile.legacy.contains_key(&edit.section) {
            profile.shared.entry(locale).or_default().insert(edit.section, edit.page_id);
        } else {
            if let Some(row) = profile.shared.get_mut(&locale) {
                row.remove(&edit.section);
            }
            profile.shared.retain(|_, row| !row.is_empty());
        }
        if profile != previous {
            let count: usize = std::iter::once(&profile.shared)
                .chain(profile.targets.values())
                .flat_map(|map| map.values().map(BTreeMap::len))
                .sum();
            if count > MAX_ASSIGNMENTS {
                return Err(ChannelError::Validation("too many homepage assignments".into()));
            }
            profile.revision = profile.revision.checked_add(1)
                .ok_or_else(|| ChannelError::Conflict("homepage revision limit reached".into()))?;
            let settings = profile.clone().into_settings(row.settings.clone())?;
            let mut active: crate::entities::channel::ActiveModel = row.into();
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
    fn target_inherits_only_its_channel_and_exact_locale() {
        let shared = Uuid::from_u128(1);
        let override_page = Uuid::from_u128(2);
        let web = Uuid::from_u128(3);
        let mobile = Uuid::from_u128(4);
        let mut channel = ChannelHomepages::default();
        channel.shared.entry("ru".into()).or_default().insert("site".into(), Some(shared));
        channel.targets.entry(web).or_default().entry("ru".into()).or_default()
            .insert("site".into(), Some(override_page));
        assert_eq!(channel.effective(Some(mobile), "ru", "site"), Some(shared));
        assert_eq!(channel.effective(Some(web), "ru", "site"), Some(override_page));
        assert_eq!(channel.effective(Some(web), "en", "site"), None);
        assert_eq!(ChannelHomepages::default().effective(Some(web), "ru", "site"), None);
    }
}
