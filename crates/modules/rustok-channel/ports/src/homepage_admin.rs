//! Portable, bounded operator projections of Channel-owned homepage settings.
use std::collections::BTreeSet;

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError, TenantLocale};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::normalize_channel_selection_slug;

pub const CHANNEL_HOMEPAGE_ADMIN_READ_CLAIM: &str = "channel:homepage_admin:read";
pub const MAX_HOMEPAGE_DIRECTORY_CHANNELS: usize = 1024;
pub const MAX_HOMEPAGE_DIRECTORY_TARGETS: usize = 4096;
pub const MAX_HOMEPAGE_WORKSPACE_ENTRIES: usize = 2048;
pub const CHANNEL_HOMEPAGE_SECTIONS: [&str; 7] = [
    "site",
    "shop",
    "blog",
    "forum",
    "category",
    "forum_category",
    "forum_topic",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelHomepageTargetOption {
    pub id: Uuid,
    pub target_type: String,
    pub label: String,
}

impl ChannelHomepageTargetOption {
    pub fn is_web(&self) -> bool {
        self.target_type == "web_domain"
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelHomepageChannelOption {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub targets: Vec<ChannelHomepageTargetOption>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelHomepageDirectory {
    pub tenant_id: Uuid,
    pub channels: Vec<ChannelHomepageChannelOption>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelHomepageWorkspaceReadRequest {
    pub channel_id: Uuid,
    pub target_id: Option<Uuid>,
    /// Exact enabled locales and available sections already admitted by Pages.
    pub locales: Vec<String>,
    pub sections: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelHomepageAssignmentRow {
    pub locale: String,
    pub section: String,
    pub page_id: Option<Uuid>,
    pub inherited_page_id: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelHomepageWorkspaceSnapshot {
    pub tenant_id: Uuid,
    pub channel_id: Uuid,
    pub target_id: Option<Uuid>,
    pub revision: i32,
    pub assignments: Vec<ChannelHomepageAssignmentRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelHomepageWebWorkspaceReadRequest {
    pub channel_id: Uuid,
    pub target_id: Option<Uuid>,
    pub locales: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelHomepageWebRoute {
    pub locale: String,
    pub explicit_shop_segment: Option<String>,
    pub inherited_shop_segment: String,
    pub explicit_blog_segment: Option<String>,
    pub effective_blog_segment: String,
    pub explicit_forum_segment: Option<String>,
    pub effective_forum_segment: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelHomepageWebWorkspaceSnapshot {
    pub tenant_id: Uuid,
    pub channel_id: Uuid,
    pub target_id: Option<Uuid>,
    pub revision: i32,
    pub hide_locale_prefix: Option<bool>,
    /// None inherits the Modules global default; Channel does not resolve it.
    pub inherited_hide_locale_prefix: Option<bool>,
    pub routes: Vec<ChannelHomepageWebRoute>,
}

/// Native Channel owns active directory membership, target attachment and
/// assignment inheritance. Pages owns publication eligibility and RBAC.
/// Directory order is the owner's catalog order, with targets in attachment
/// order. No truncation: exceeding a bound is an explicit error. Workspace
/// returns one ordered row for every requested locale/section pair, including
/// unassigned rows, in the same committed snapshot as the exact revision.
/// Missing, inactive or foreign channel/target is NotFound, never unscoped.
#[async_trait]
pub trait ChannelHomepageAdminReadPort: Send + Sync {
    async fn list_homepage_directory(
        &self,
        context: PortContext,
    ) -> Result<ChannelHomepageDirectory, PortError>;
    async fn read_homepage_workspace(
        &self,
        context: PortContext,
        request: ChannelHomepageWorkspaceReadRequest,
    ) -> Result<ChannelHomepageWorkspaceSnapshot, PortError>;
    /// Read only an active Channel with an attached Web target (or its shared
    /// Web settings); missing, inactive or non-Web explicit targets are NotFound.
    async fn read_homepage_web_workspace(
        &self,
        context: PortContext,
        request: ChannelHomepageWebWorkspaceReadRequest,
    ) -> Result<ChannelHomepageWebWorkspaceSnapshot, PortError>;
}

/// Dedicated host grant follows authenticated Pages management admission.
/// An authorized service principal must remain a service, not a fake user.
pub fn validate_homepage_admin_read_context(context: &PortContext) -> Result<Uuid, PortError> {
    validate_homepage_admin_context(
        context,
        CHANNEL_HOMEPAGE_ADMIN_READ_CLAIM,
        PortCallPolicy::read(),
    )
}

pub(crate) fn validate_homepage_admin_context(
    context: &PortContext,
    claim: &str,
    policy: PortCallPolicy,
) -> Result<Uuid, PortError> {
    context.require_policy(policy)?;
    if !matches!(
        context.actor.kind,
        PortActorKind::User | PortActorKind::Service
    ) || !context
        .actor
        .id
        .parse::<Uuid>()
        .is_ok_and(|id| !id.is_nil())
        || !context.claims.iter().any(|granted| granted == claim)
    {
        return Err(PortError::forbidden(
            "channel.homepage_admin_forbidden",
            "Homepage administration requires a trusted admitted principal",
        ));
    }
    let tenant_id = context
        .tenant_id
        .parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil());
    if context.deadline_ms.unwrap_or_default() > 30_000
        || context.channel.is_some()
        || TenantLocale::new(&context.locale).is_err()
        || context.correlation_id.trim().is_empty()
    {
        return Err(PortError::validation(
            "channel.homepage_admin_context_invalid",
            "Invalid homepage administration scope or deadline",
        ));
    }
    tenant_id.ok_or_else(|| {
        PortError::validation(
            "channel.homepage_admin_context_invalid",
            "Invalid homepage administration tenant",
        )
    })
}

fn invalid_projection() -> PortError {
    PortError::invariant_violation(
        "channel.homepage_admin_projection_invalid",
        "Channel homepage administration projection is inconsistent",
    )
}

impl ChannelHomepageDirectory {
    pub fn validate(&self, tenant_id: Uuid) -> Result<(), PortError> {
        if tenant_id.is_nil()
            || self.tenant_id != tenant_id
            || self.channels.len() > MAX_HOMEPAGE_DIRECTORY_CHANNELS
        {
            return Err(invalid_projection());
        }
        let mut channels = BTreeSet::new();
        let mut slugs = BTreeSet::new();
        let mut targets = BTreeSet::new();
        for channel in &self.channels {
            if channel.id.is_nil()
                || !channels.insert(channel.id)
                || !slugs.insert(&channel.slug)
                || !normalize_channel_selection_slug(&channel.slug)
                    .is_ok_and(|slug| slug == channel.slug)
                || channel.name.trim().is_empty()
                || channel.name.chars().count() > 255
                || channel.name.contains('\0')
            {
                return Err(invalid_projection());
            }
            for target in &channel.targets {
                if target.id.is_nil()
                    || !targets.insert(target.id)
                    || targets.len() > MAX_HOMEPAGE_DIRECTORY_TARGETS
                    || target.label.trim().is_empty()
                    || target.label.chars().count() > 500
                    || target.label.contains('\0')
                    || !matches!(
                        target.target_type.as_str(),
                        "web_domain" | "mobile_app" | "api_client" | "embedded" | "external"
                    )
                {
                    return Err(invalid_projection());
                }
            }
        }
        Ok(())
    }
}

fn valid_homepage_locales(locales: &[String]) -> bool {
    if locales.is_empty() || locales.len() > MAX_HOMEPAGE_WORKSPACE_ENTRIES {
        return false;
    }
    let mut seen = BTreeSet::new();
    locales.iter().all(|locale| {
        TenantLocale::new(locale).is_ok_and(|value| value.as_str() == locale) && seen.insert(locale)
    })
}

impl ChannelHomepageWorkspaceReadRequest {
    pub fn validate(&self) -> Result<(), PortError> {
        let invalid = || {
            PortError::validation(
                "channel.homepage_workspace_request_invalid",
                "Invalid homepage workspace scope or bounds",
            )
        };
        if self.channel_id.is_nil()
            || self.target_id.is_some_and(|id| id.is_nil())
            || !valid_homepage_locales(&self.locales)
            || self.sections.len() > CHANNEL_HOMEPAGE_SECTIONS.len()
            || self.locales.len().saturating_mul(self.sections.len())
                > MAX_HOMEPAGE_WORKSPACE_ENTRIES
        {
            return Err(invalid());
        }
        let mut sections = BTreeSet::new();
        if self.sections.iter().any(|section| {
            !CHANNEL_HOMEPAGE_SECTIONS.contains(&section.as_str()) || !sections.insert(section)
        }) {
            return Err(invalid());
        }
        Ok(())
    }
}

impl ChannelHomepageWorkspaceSnapshot {
    pub fn validate(
        &self,
        tenant_id: Uuid,
        request: &ChannelHomepageWorkspaceReadRequest,
    ) -> Result<(), PortError> {
        request.validate()?;
        if tenant_id.is_nil()
            || self.tenant_id != tenant_id
            || self.channel_id != request.channel_id
            || self.target_id != request.target_id
            || self.revision < 0
            || self.assignments.len() != request.locales.len() * request.sections.len()
        {
            return Err(invalid_projection());
        }
        let expected = request.locales.iter().flat_map(|locale| {
            request
                .sections
                .iter()
                .map(move |section| (locale, section))
        });
        for (row, (locale, section)) in self.assignments.iter().zip(expected) {
            if &row.locale != locale
                || &row.section != section
                || row.page_id.is_some_and(|id| id.is_nil())
                || row.inherited_page_id.is_some_and(|id| id.is_nil())
                || (request.target_id.is_none() && row.inherited_page_id.is_some())
            {
                return Err(invalid_projection());
            }
        }
        Ok(())
    }
}

impl ChannelHomepageWebWorkspaceReadRequest {
    pub fn validate(&self) -> Result<(), PortError> {
        if self.channel_id.is_nil()
            || self.target_id.is_some_and(|id| id.is_nil())
            || !valid_homepage_locales(&self.locales)
        {
            return Err(PortError::validation(
                "channel.homepage_workspace_request_invalid",
                "Invalid homepage Web workspace scope or bounds",
            ));
        }
        Ok(())
    }
}

impl ChannelHomepageWebWorkspaceSnapshot {
    pub fn validate(
        &self,
        tenant_id: Uuid,
        request: &ChannelHomepageWebWorkspaceReadRequest,
    ) -> Result<(), PortError> {
        use super::{
            DEFAULT_BLOG_SEGMENT, DEFAULT_FORUM_SEGMENT, DEFAULT_SHOP_SEGMENT,
            normalize_section_segment,
        };
        request.validate()?;
        if tenant_id.is_nil()
            || self.tenant_id != tenant_id
            || self.channel_id != request.channel_id
            || self.target_id != request.target_id
            || self.revision < 0
            || self.routes.len() != request.locales.len()
            || (self.target_id.is_none() && self.inherited_hide_locale_prefix.is_some())
        {
            return Err(invalid_projection());
        }
        let canonical = |segment: &str, default: &str| {
            segment == default
                || normalize_section_segment(segment, &request.locales, default)
                    .is_some_and(|value| value == segment)
        };
        // Explicit editor values can include old invalid overrides for repair;
        // constrain their encoding, and verify every resolved route separately.
        let bounded = |segment: &Option<String>| {
            segment
                .as_ref()
                .is_none_or(|s| s.len() <= 512 && !s.contains('\0'))
        };
        for (row, locale) in self.routes.iter().zip(&request.locales) {
            if &row.locale != locale
                || !bounded(&row.explicit_shop_segment)
                || !bounded(&row.explicit_blog_segment)
                || !bounded(&row.explicit_forum_segment)
                || !canonical(&row.inherited_shop_segment, DEFAULT_SHOP_SEGMENT)
                || !canonical(&row.effective_blog_segment, DEFAULT_BLOG_SEGMENT)
                || !canonical(&row.effective_forum_segment, DEFAULT_FORUM_SEGMENT)
                || (self.target_id.is_none() && row.inherited_shop_segment != DEFAULT_SHOP_SEGMENT)
            {
                return Err(invalid_projection());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{PortActor, PortErrorKind};
    use std::time::Duration;

    #[test]
    fn homepage_admin_requires_exact_granted_principal_and_bounded_scope() {
        let tenant = Uuid::new_v4();
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "fixture",
        )
        .with_claim(CHANNEL_HOMEPAGE_ADMIN_READ_CLAIM)
        .with_deadline(Duration::from_secs(2));
        assert_eq!(
            validate_homepage_admin_read_context(&context).unwrap(),
            tenant
        );
        let mut denied = context.clone();
        denied.claims.clear();
        assert_eq!(
            validate_homepage_admin_read_context(&denied)
                .unwrap_err()
                .kind,
            PortErrorKind::Forbidden
        );
        let mut wrong_scope = context.clone();
        wrong_scope.channel = Some("web".into());
        assert_eq!(
            validate_homepage_admin_read_context(&wrong_scope)
                .unwrap_err()
                .kind,
            PortErrorKind::Validation
        );
        assert_eq!(
            validate_homepage_admin_read_context(&context.with_deadline(Duration::from_secs(31)))
                .unwrap_err()
                .kind,
            PortErrorKind::Validation
        );
    }

    #[test]
    fn directory_and_workspace_validate_correlated_identity_and_complete_ordered_rows() {
        let (tenant, channel, target) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let mut directory = ChannelHomepageDirectory {
            tenant_id: tenant,
            channels: vec![ChannelHomepageChannelOption {
                id: channel,
                slug: "web".into(),
                name: "Web".into(),
                targets: vec![ChannelHomepageTargetOption {
                    id: target,
                    target_type: "web_domain".into(),
                    label: "example.test".into(),
                }],
            }],
        };
        assert!(directory.validate(tenant).is_ok());
        assert!(directory.validate(Uuid::new_v4()).is_err());
        let duplicate = directory.channels[0].targets[0].clone();
        directory.channels[0].targets.push(duplicate);
        assert!(directory.validate(tenant).is_err());
        let request = ChannelHomepageWorkspaceReadRequest {
            channel_id: channel,
            target_id: Some(target),
            locales: vec!["en".into(), "fr".into()],
            sections: vec!["site".into()],
        };
        let mut workspace = ChannelHomepageWorkspaceSnapshot {
            tenant_id: tenant,
            channel_id: channel,
            target_id: Some(target),
            revision: 4,
            assignments: request
                .locales
                .iter()
                .map(|locale| ChannelHomepageAssignmentRow {
                    locale: locale.clone(),
                    section: "site".into(),
                    page_id: None,
                    inherited_page_id: None,
                })
                .collect(),
        };
        assert!(workspace.validate(tenant, &request).is_ok());
        workspace.assignments.swap(0, 1);
        assert!(workspace.validate(tenant, &request).is_err());
        workspace.assignments.pop();
        assert!(workspace.validate(tenant, &request).is_err());
    }

    #[test]
    fn web_projection_checks_exact_cohort_and_resolved_route_safety() {
        let (tenant, channel) = (Uuid::new_v4(), Uuid::new_v4());
        let request = ChannelHomepageWebWorkspaceReadRequest {
            channel_id: channel,
            target_id: None,
            locales: vec!["en".into()],
        };
        let mut snapshot = ChannelHomepageWebWorkspaceSnapshot {
            tenant_id: tenant,
            channel_id: channel,
            target_id: None,
            revision: 0,
            hide_locale_prefix: None,
            inherited_hide_locale_prefix: None,
            routes: vec![ChannelHomepageWebRoute {
                locale: "en".into(),
                explicit_shop_segment: None,
                inherited_shop_segment: "shop".into(),
                explicit_blog_segment: None,
                effective_blog_segment: "blog".into(),
                explicit_forum_segment: None,
                effective_forum_segment: "forum".into(),
            }],
        };
        assert!(snapshot.validate(tenant, &request).is_ok());
        snapshot.routes[0].effective_blog_segment = "api".into();
        assert!(snapshot.validate(tenant, &request).is_err());
        snapshot.routes[0].effective_blog_segment = "blog".into();
        snapshot.inherited_hide_locale_prefix = Some(false);
        assert!(snapshot.validate(tenant, &request).is_err());
    }
}
