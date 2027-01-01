//! Channel-owned channel/target landing assignments. Pages owns the linked publication.
use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortContext, PortError, TenantLocale};
use rustok_channel_ports::{
    CHANNEL_HOMEPAGE_READ_CLAIM, ChannelHomepageAssignment, ChannelHomepageReadPort,
    ChannelHomepageSelection, ChannelHomepageSlot,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect, Set,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::entities::{channel, channel_target};
use crate::services::channel_service::normalize_channel_slug;
use crate::{ChannelError, ChannelResult, ChannelService, ChannelTargetType};

pub const HOMEPAGE_ASSIGNMENTS_KEY: &str = "pages_homepage_assignments";

pub use rustok_channel_ports::CHANNEL_HOMEPAGE_SECTIONS as SECTIONS;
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
        self.entries(target)?
            .get(locale)?
            .get(section)
            .copied()
            .flatten()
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

    pub fn project_homepage_workspace(
        &self,
        tenant_id: Uuid,
        request: &rustok_channel_ports::ChannelHomepageWorkspaceReadRequest,
    ) -> rustok_channel_ports::ChannelHomepageWorkspaceSnapshot {
        use rustok_channel_ports::{
            ChannelHomepageAssignmentRow, ChannelHomepageWorkspaceSnapshot,
        };
        let mut assignments = Vec::with_capacity(request.locales.len() * request.sections.len());
        for locale in &request.locales {
            for section in &request.sections {
                let (page_id, inherited_page_id) = match request.target_id {
                    Some(id) => (
                        self.explicit(Some(id), locale, section),
                        self.effective(None, locale, section),
                    ),
                    None => (self.effective(None, locale, section), None),
                };
                assignments.push(ChannelHomepageAssignmentRow {
                    locale: locale.clone(),
                    section: section.clone(),
                    page_id,
                    inherited_page_id,
                });
            }
        }
        ChannelHomepageWorkspaceSnapshot {
            tenant_id,
            channel_id: request.channel_id,
            target_id: request.target_id,
            revision: self.revision,
            assignments,
        }
    }

    /// Remove data belonging to a target that was deleted or changed type.
    pub(crate) fn remove_web_target(&mut self, target: Uuid) -> bool {
        let removed_assignments = self.targets.remove(&target).is_some();
        let removed_routing = self.web_targets.remove(&target).is_some();
        removed_assignments || removed_routing
    }

    /// Old releases could leave unattached target records inside the profile.
    /// Sweep them before enforcing limits on new, valid profile edits.
    pub(crate) fn retain_attached_web_targets(&mut self, attached: &BTreeSet<Uuid>) {
        self.targets.retain(|id, _| attached.contains(id));
        self.web_targets
            .retain(|id, routing| attached.contains(id) && !routing.is_empty());
    }

    pub fn into_settings(self, mut settings: Value) -> ChannelResult<Value> {
        let object = settings.as_object_mut().ok_or_else(|| {
            ChannelError::Validation("channel settings must be a JSON object".into())
        })?;
        object.insert(
            HOMEPAGE_ASSIGNMENTS_KEY.to_owned(),
            serde_json::to_value(self)?,
        );
        Ok(settings)
    }
}

pub fn in_process_homepage_read_port(
    db: sea_orm::DatabaseConnection,
) -> std::sync::Arc<dyn ChannelHomepageReadPort> {
    std::sync::Arc::new(ChannelService::new(db))
}

#[async_trait]
impl ChannelHomepageReadPort for ChannelService {
    async fn read_homepage(
        &self,
        context: PortContext,
        selected: Option<&ChannelHomepageSelection>,
        slot: ChannelHomepageSlot,
    ) -> Result<ChannelHomepageAssignment, PortError> {
        context.require_read_semantics()?;
        if context.actor.kind != PortActorKind::Service
            || context.actor.id.trim().is_empty()
            || !context
                .claims
                .iter()
                .any(|claim| claim == CHANNEL_HOMEPAGE_READ_CLAIM)
        {
            return Err(PortError::forbidden(
                "channel.homepage_read_forbidden",
                "Channel homepage reads require the dedicated service grant",
            ));
        }
        let tenant_id = crate::ports::parse_tenant_id(&context)?;
        let deadline = std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default());
        let invalid = || {
            PortError::validation(
                "channel.homepage_read_invalid",
                "Invalid Channel homepage selection or deadline",
            )
        };
        let locale = TenantLocale::new(&context.locale)
            .map_err(|_| invalid())?
            .into_inner();
        if deadline > std::time::Duration::from_secs(30)
            || selected.is_some_and(|value| {
                value.id.is_nil()
                    || !normalize_channel_slug(&value.slug).is_ok_and(|slug| slug == value.slug)
                    || value.web_domain.as_ref().is_some_and(|domain| {
                        domain.len() > 253
                            || ChannelTargetType::WebDomain
                                .normalize_value(domain)
                                .is_none()
                    })
            })
        {
            return Err(invalid());
        }
        let section = match slot {
            ChannelHomepageSlot::Site => "site",
            ChannelHomepageSlot::Category => "category",
            ChannelHomepageSlot::Shop => "shop",
            ChannelHomepageSlot::Blog => "blog",
            ChannelHomepageSlot::Forum => "forum",
            ChannelHomepageSlot::ForumCategory => "forum_category",
            ChannelHomepageSlot::ForumTopic => "forum_topic",
        };
        tokio::time::timeout(
            deadline,
            self.read_homepage_snapshot(tenant_id, selected, &locale, section),
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "channel.homepage_read_timeout",
                "Channel homepage read timed out",
            )
        })?
        .map_err(crate::ports::map_channel_error)
    }
}

/// The same Channel row supplies both the profile CAS and publication
/// policy. No caller-supplied directory can grant an unsupported language.
pub(crate) fn homepage_policy_locales(
    row: &channel::Model,
    expected: Option<(i64, &[String])>,
    locale: Option<&str>,
) -> ChannelResult<Vec<String>> {
    let config = rustok_channel_ports::ChannelLocaleConfiguration::from_settings(&row.settings)
        .map_err(|error| ChannelError::Validation(error.message))?;
    let locales: Vec<String> = config
        .policy
        .locales
        .iter()
        .map(|value| value.as_str().to_owned())
        .collect();
    if let Some((revision, observed)) = expected {
        if revision != config.revision || observed != locales.as_slice() {
            return Err(ChannelError::Conflict(
                "Channel language policy changed; reload the workspace".into(),
            ));
        }
    }
    if locale.is_some_and(|locale| !locales.iter().any(|enabled| enabled == locale)) {
        return Err(ChannelError::Validation(
            "Homepage language is not enabled on this Channel".into(),
        ));
    }
    Ok(locales)
}

impl ChannelService {
    async fn read_homepage_snapshot(
        &self,
        tenant_id: Uuid,
        selected: Option<&ChannelHomepageSelection>,
        locale: &str,
        section: &str,
    ) -> ChannelResult<ChannelHomepageAssignment> {
        use ChannelHomepageAssignment::{Assigned, TenantWithoutChannels, Unassigned};

        let scoped = channel::Entity::find().filter(channel::Column::TenantId.eq(tenant_id));
        let Some(selected) = selected else {
            let existing = scoped
                .select_only()
                .column(channel::Column::Id)
                .into_tuple::<Uuid>()
                .one(&self.db)
                .await?;
            return Ok(if existing.is_some() {
                Unassigned
            } else {
                TenantWithoutChannels
            });
        };

        let txn = self.begin_resolution_snapshot().await?;
        let row = scoped
            .filter(channel::Column::Id.eq(selected.id))
            .filter(channel::Column::Slug.eq(selected.slug.as_str()))
            .filter(channel::Column::IsActive.eq(true))
            .one(&txn)
            .await?;
        let Some(row) = row else {
            txn.commit().await?;
            return Ok(Unassigned);
        };
        let profile = ChannelHomepages::from_channel_settings(&row.settings)?;
        let target = if let Some(value) = selected.web_domain.as_deref() {
            let domain = ChannelTargetType::WebDomain
                .normalize_value(value)
                .ok_or_else(|| ChannelError::Validation("invalid homepage Web target".into()))?;
            let target = channel_target::Entity::find()
                .filter(channel_target::Column::TenantId.eq(tenant_id))
                .filter(channel_target::Column::ChannelId.eq(row.id))
                .filter(channel_target::Column::TargetType.eq("web_domain"))
                .filter(channel_target::Column::Value.eq(domain))
                .one(&txn)
                .await?;
            let Some(target) = target else {
                // A formerly admitted host is no longer attached to this
                // channel. Never reinterpret it as a channel-only selection.
                txn.commit().await?;
                return Ok(Unassigned);
            };
            Some(target.id)
        } else {
            None
        };
        txn.commit().await?;

        let allow_locale_fallback = profile.explicit(target, locale, section).is_none()
            && !profile
                .shared
                .get(locale)
                .is_some_and(|entries| entries.contains_key(section));
        Ok(profile
            .effective(target, locale, section)
            .filter(|page_id| !page_id.is_nil())
            .map_or(Unassigned, |page_id| Assigned {
                page_id,
                allow_locale_fallback,
            }))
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
    /// Read only attached Web IDs under the already-held channel parent fence.
    pub(crate) async fn attached_homepage_web_targets(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        channel_id: Uuid,
    ) -> ChannelResult<BTreeSet<Uuid>> {
        Ok(channel_target::Entity::find()
            .filter(channel_target::Column::TenantId.eq(tenant_id))
            .filter(channel_target::Column::ChannelId.eq(channel_id))
            .filter(channel_target::Column::TargetType.eq("web_domain"))
            .select_only()
            .column(channel_target::Column::Id)
            .into_tuple::<Uuid>()
            .all(txn)
            .await?
            .into_iter()
            .collect())
    }

    /// Called after target DML in the same owner transaction; the channel row
    /// and namespace were locked before the child row or generation write.
    /// No new parent lock order is introduced, and any failure rolls back
    /// the target change too.
    pub(crate) async fn remove_target_homepage_profile_on(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        channel_id: Uuid,
        target_id: Uuid,
    ) -> ChannelResult<()> {
        let row = Self::load_channel_for_write(txn, tenant_id, channel_id).await?;
        if row.settings.get(HOMEPAGE_ASSIGNMENTS_KEY).is_none() {
            return Ok(());
        }
        let mut profile = ChannelHomepages::from_channel_settings(&row.settings)?;
        if !profile.remove_web_target(target_id) {
            return Ok(());
        }
        self.persist_homepage_profile_on(txn, row, &mut profile)
            .await
    }

    /// Store a profile change in the transaction that admitted the Channel.
    /// The revision is an owner compare-and-swap witness; verify the exact
    /// settings before emitting the resulting index revision.
    pub(crate) async fn persist_homepage_profile_on(
        &self,
        txn: &DatabaseTransaction,
        row: channel::Model,
        profile: &mut ChannelHomepages,
    ) -> ChannelResult<()> {
        if profile.revision < 0 {
            return Err(ChannelError::Conflict("invalid homepage revision".into()));
        }
        profile.revision = profile
            .revision
            .checked_add(1)
            .ok_or_else(|| ChannelError::Conflict("homepage revision limit reached".into()))?;
        let settings = profile.clone().into_settings(row.settings.clone())?;
        let tenant_id = row.tenant_id;
        let channel_id = row.id;
        let mut active: channel::ActiveModel = row.into();
        active.settings = Set(settings.clone());
        active.updated_at = Set(chrono::Utc::now().into());
        active.update(txn).await?;
        let persisted = Self::load_channel_for_write(txn, tenant_id, channel_id).await?;
        if persisted.settings != settings {
            return Err(ChannelError::Database(sea_orm::DbErr::Custom(
                "Channel homepage profile write did not persist exact settings".into(),
            )));
        }
        self.publish_index_refresh(txn, tenant_id, channel_id, false)
            .await?;
        Ok(())
    }

    /// Exact assignment projection for an admitted administration workspace.
    /// Storage settings, parked targets and unrelated locale rows remain private.
    pub(crate) async fn homepage_workspace_snapshot(
        &self,
        tenant_id: Uuid,
        request: &rustok_channel_ports::ChannelHomepageWorkspaceReadRequest,
    ) -> ChannelResult<rustok_channel_ports::ChannelHomepageWorkspaceSnapshot> {
        let txn = self.begin_resolution_snapshot().await?;
        let row = Self::ensure_channel_for_tenant_on(&txn, tenant_id, request.channel_id).await?;
        if !row.is_active {
            return Err(ChannelError::InactiveChannel(request.channel_id));
        }
        if let Some(target_id) = request.target_id {
            let attached = channel_target::Entity::find_by_id(target_id)
                .filter(channel_target::Column::TenantId.eq(tenant_id))
                .filter(channel_target::Column::ChannelId.eq(request.channel_id))
                .one(&txn)
                .await?;
            if attached.is_none() {
                return Err(ChannelError::NotFound(target_id));
            }
        }
        let locales = homepage_policy_locales(&row, None, None)?;
        if request.locales != locales {
            return Err(ChannelError::Conflict(
                "Channel language policy changed; reload the workspace".into(),
            ));
        }
        let profile = ChannelHomepages::from_channel_settings(&row.settings)?;
        let snapshot = profile.project_homepage_workspace(tenant_id, request);
        txn.commit().await?;
        Ok(snapshot)
    }

    /// Mutate only the dedicated profile under the Channel owner lock, never replace
    /// unrelated channel settings or authorize through a target supplied by another channel.
    pub async fn set_homepage_assignment(
        &self,
        tenant_id: Uuid,
        channel_id: Uuid,
        edit: HomepageEdit,
    ) -> ChannelResult<ChannelHomepages> {
        let txn = self.begin_write_tx(tenant_id).await?;
        match self
            .set_homepage_assignment_in_tx(&txn, tenant_id, channel_id, edit, None)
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

    pub(crate) async fn set_homepage_assignment_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        channel_id: Uuid,
        edit: HomepageEdit,
        expected_locale_policy: Option<(i64, &[String])>,
    ) -> ChannelResult<ChannelHomepages> {
        let locale = TenantLocale::new(&edit.locale)
            .map_err(|_| ChannelError::Validation("invalid homepage locale".into()))?
            .into_inner();
        if !SECTIONS.contains(&edit.section.as_str())
            || edit.page_id.is_some_and(|page| page.is_nil())
            || edit.expected_revision < 0
        {
            return Err(ChannelError::Validation(
                "invalid homepage assignment".into(),
            ));
        }
        let row = Self::load_channel_for_write(txn, tenant_id, channel_id).await?;
        if !row.is_active {
            return Err(ChannelError::InactiveChannel(channel_id));
        }
        homepage_policy_locales(&row, expected_locale_policy, Some(&locale))?;
        if let Some(target_id) = edit.target_id {
            let target = channel_target::Entity::find_by_id(target_id)
                .filter(channel_target::Column::TenantId.eq(tenant_id))
                .filter(channel_target::Column::ChannelId.eq(channel_id))
                .one(txn)
                .await?
                .ok_or(ChannelError::NotFound(target_id))?;
            if ChannelTargetType::parse(&target.target_type) != Some(ChannelTargetType::WebDomain) {
                return Err(ChannelError::Validation(
                    "this target does not publish Pages".into(),
                ));
            }
        }
        let mut profile = ChannelHomepages::from_channel_settings(&row.settings)?;
        if profile.revision != edit.expected_revision {
            return Err(ChannelError::Conflict(
                "Homepage assignments have changed".into(),
            ));
        }
        let previous = profile.clone();
        profile.retain_attached_web_targets(
            &Self::attached_homepage_web_targets(txn, tenant_id, channel_id).await?,
        );
        if let Some(target_id) = edit.target_id {
            if let Some(page_id) = edit.page_id {
                profile
                    .targets
                    .entry(target_id)
                    .or_default()
                    .entry(locale)
                    .or_default()
                    .insert(edit.section, Some(page_id));
            } else if let Some(target) = profile.targets.get_mut(&target_id) {
                if let Some(row) = target.get_mut(&locale) {
                    row.remove(&edit.section);
                }
                target.retain(|_, row| !row.is_empty());
                profile.targets.retain(|_, target| !target.is_empty());
            }
        } else if edit.page_id.is_some() || profile.legacy.contains_key(&edit.section) {
            profile
                .shared
                .entry(locale)
                .or_default()
                .insert(edit.section, edit.page_id);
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
                return Err(ChannelError::Validation(
                    "too many homepage assignments".into(),
                ));
            }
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
    fn forum_layout_assignments_are_independent() {
        let mut channel = ChannelHomepages::default();
        let home = Uuid::from_u128(1);
        let category = Uuid::from_u128(2);
        let topic = Uuid::from_u128(3);
        let target = Uuid::from_u128(4);
        channel.shared.entry("ru".into()).or_default().extend([
            ("forum".into(), Some(home)),
            ("forum_category".into(), Some(category)),
        ]);
        channel
            .targets
            .entry(target)
            .or_default()
            .entry("ru".into())
            .or_default()
            .insert("forum_topic".into(), Some(topic));
        assert_eq!(channel.effective(Some(target), "ru", "forum"), Some(home));
        assert_eq!(
            channel.effective(Some(target), "ru", "forum_category"),
            Some(category)
        );
        assert_eq!(
            channel.effective(Some(target), "ru", "forum_topic"),
            Some(topic)
        );
        assert_eq!(channel.effective(None, "ru", "forum_topic"), None);
        assert_eq!(
            channel.effective(Some(target), "en", "forum_category"),
            None
        );
    }

    #[test]
    fn target_inherits_only_its_channel_and_exact_locale() {
        let shared = Uuid::from_u128(1);
        let override_page = Uuid::from_u128(2);
        let web = Uuid::from_u128(3);
        let mobile = Uuid::from_u128(4);
        let mut channel = ChannelHomepages::default();
        channel
            .shared
            .entry("ru".into())
            .or_default()
            .insert("site".into(), Some(shared));
        channel
            .targets
            .entry(web)
            .or_default()
            .entry("ru".into())
            .or_default()
            .insert("site".into(), Some(override_page));
        assert_eq!(channel.effective(Some(mobile), "ru", "site"), Some(shared));
        assert_eq!(
            channel.effective(Some(web), "ru", "site"),
            Some(override_page)
        );
        assert_eq!(channel.effective(Some(web), "en", "site"), None);
        assert_eq!(
            ChannelHomepages::default().effective(Some(web), "ru", "site"),
            None
        );
    }
}
