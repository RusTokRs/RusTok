//! Receipt-bound Channel homepage commands, separate from operator reads.
use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError, TenantLocale};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    CHANNEL_HOMEPAGE_SECTIONS, ChannelHomepageWebWorkspaceReadRequest,
    ChannelHomepageWebWorkspaceSnapshot, ChannelHomepageWorkspaceReadRequest,
    ChannelHomepageWorkspaceSnapshot,
};

pub const CHANNEL_HOMEPAGE_ADMIN_WRITE_CLAIM: &str = "channel:homepage_admin:write";

/// Stable operator intent. Live permission/cohort evidence is separate so an
/// exact completed replay does not depend on current publication or locales.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum ChannelHomepageCommand {
    Assign {
        channel_id: Uuid,
        target_id: Option<Uuid>,
        expected_revision: i32,
        locale: String,
        section: String,
        page_id: Option<Uuid>,
    },
    WebRouting {
        channel_id: Uuid,
        target_id: Option<Uuid>,
        expected_revision: i32,
        locale: String,
        segment: Option<String>,
        blog_segment: Option<String>,
        forum_segment: Option<String>,
        hide_locale_prefix: Option<bool>,
    },
}

/// Admitted by the trusted Pages consumer for a fresh execution only. Pages
/// owns the publication check; Channel owns attachment, CAS and profile writes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum ChannelHomepageCommandAdmission {
    Assign {
        locale_policy_revision: i64,
        locales: Vec<String>,
        sections: Vec<String>,
    },
    WebRouting {
        locale_policy_revision: i64,
        locales: Vec<String>,
        can_edit_shop_urls: bool,
        can_edit_blog_segment: bool,
        can_edit_forum_segment: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum ChannelHomepageCommandResult {
    Assign {
        scope: ChannelHomepageWorkspaceReadRequest,
        snapshot: ChannelHomepageWorkspaceSnapshot,
    },
    WebRouting {
        scope: ChannelHomepageWebWorkspaceReadRequest,
        snapshot: ChannelHomepageWebWorkspaceSnapshot,
        shop_edit_admitted: bool,
    },
}

#[async_trait]
pub trait ChannelHomepageAdminWritePort: Send + Sync {
    /// Read-only exact historical receipt. None is not an authorization or a
    /// reservation: fresh execution still requires admission and the owner fence.
    async fn observe_homepage_command(
        &self,
        context: PortContext,
        command: ChannelHomepageCommand,
    ) -> Result<Option<ChannelHomepageCommandResult>, PortError>;
    /// A stable key and actor bind one command. Completed results replay even
    /// when current settings/targets change; timeout is not proof of rollback.
    async fn execute_homepage_command(
        &self,
        context: PortContext,
        command: ChannelHomepageCommand,
        admission: ChannelHomepageCommandAdmission,
    ) -> Result<ChannelHomepageCommandResult, PortError>;
}

fn invalid() -> PortError {
    PortError::validation(
        "channel.homepage_command_invalid",
        "Invalid homepage command or admission",
    )
}
fn invalid_receipt() -> PortError {
    PortError::invariant_violation(
        "channel.homepage_receipt_invalid",
        "Channel homepage command receipt is inconsistent",
    )
}

pub fn validate_homepage_admin_write_context(context: &PortContext) -> Result<Uuid, PortError> {
    let tenant = super::homepage_admin::validate_homepage_admin_context(
        context,
        CHANNEL_HOMEPAGE_ADMIN_WRITE_CLAIM,
        PortCallPolicy::write(),
    )?;
    if !context.idempotency_key.as_ref().is_some_and(|key| {
        !key.trim().is_empty() && key.trim() == key && key.len() <= 191 && !key.contains('\0')
    }) {
        return Err(invalid());
    }
    Ok(tenant)
}

impl ChannelHomepageCommand {
    pub fn scope(&self) -> (Uuid, Option<Uuid>, i32, &str) {
        match self {
            Self::Assign {
                channel_id,
                target_id,
                expected_revision,
                locale,
                ..
            }
            | Self::WebRouting {
                channel_id,
                target_id,
                expected_revision,
                locale,
                ..
            } => (*channel_id, *target_id, *expected_revision, locale),
        }
    }
    pub fn validate(&self) -> Result<(), PortError> {
        let (channel, target, revision, locale) = self.scope();
        if channel.is_nil()
            || target.is_some_and(|id| id.is_nil())
            || revision < 0
            || !TenantLocale::new(locale).is_ok_and(|value| value.as_str() == locale)
        {
            return Err(invalid());
        }
        match self {
            Self::Assign {
                section, page_id, ..
            } if !CHANNEL_HOMEPAGE_SECTIONS.contains(&section.as_str())
                || page_id.is_some_and(|id| id.is_nil()) =>
            {
                Err(invalid())
            }
            Self::WebRouting {
                segment,
                blog_segment,
                forum_segment,
                ..
            } if [segment, blog_segment, forum_segment]
                .into_iter()
                .any(|segment| {
                    segment
                        .as_ref()
                        .is_some_and(|s| s.len() > 512 || s.contains('\0'))
                }) =>
            {
                Err(invalid())
            }
            _ => Ok(()),
        }
    }
}

impl ChannelHomepageCommandAdmission {
    pub fn validate(&self, command: &ChannelHomepageCommand) -> Result<(), PortError> {
        command.validate()?;
        let (channel_id, target_id, _, locale) = command.scope();
        match (self, command) {
            (
                Self::Assign {
                    locale_policy_revision,
                    locales,
                    sections,
                },
                ChannelHomepageCommand::Assign { section, .. },
            ) => {
                if *locale_policy_revision < 0
                    || locales.len() > super::MAX_HOMEPAGE_WORKSPACE_ENTRIES
                    || sections.len() > super::CHANNEL_HOMEPAGE_SECTIONS.len()
                    || !locales.iter().any(|l| l == locale)
                    || !sections.contains(section)
                {
                    return Err(invalid());
                }
                ChannelHomepageWorkspaceReadRequest {
                    channel_id,
                    target_id,
                    locales: locales.clone(),
                    sections: sections.clone(),
                }
                .validate()
            }
            (
                Self::WebRouting {
                    locale_policy_revision,
                    locales,
                    can_edit_blog_segment,
                    can_edit_forum_segment,
                    ..
                },
                ChannelHomepageCommand::WebRouting {
                    blog_segment,
                    forum_segment,
                    ..
                },
            ) => {
                if *locale_policy_revision < 0
                    || locales.len() > super::MAX_HOMEPAGE_WORKSPACE_ENTRIES
                    || !locales.iter().any(|l| l == locale)
                    || (blog_segment.is_some() && !can_edit_blog_segment)
                    || (forum_segment.is_some() && !can_edit_forum_segment)
                {
                    return Err(invalid());
                }
                ChannelHomepageWebWorkspaceReadRequest {
                    channel_id,
                    target_id,
                    locales: locales.clone(),
                }
                .validate()
            }
            _ => Err(invalid()),
        }
    }
}

impl ChannelHomepageCommandResult {
    pub fn validate(
        &self,
        tenant_id: Uuid,
        command: &ChannelHomepageCommand,
    ) -> Result<(), PortError> {
        command.validate()?;
        let (channel, target, revision, locale) = command.scope();
        let revision_ok = |actual| actual == revision || revision.checked_add(1) == Some(actual);
        match (self, command) {
            (
                Self::Assign { scope, snapshot },
                ChannelHomepageCommand::Assign {
                    section, page_id, ..
                },
            ) => {
                if scope.channel_id != channel
                    || scope.target_id != target
                    || !scope.locales.iter().any(|l| l == locale)
                    || !scope.sections.contains(section)
                    || !revision_ok(snapshot.revision)
                {
                    return Err(invalid_receipt());
                }
                snapshot
                    .validate(tenant_id, scope)
                    .map_err(|_| invalid_receipt())?;
                if !snapshot.assignments.iter().any(|row| {
                    row.locale == locale && &row.section == section && &row.page_id == page_id
                }) {
                    return Err(invalid_receipt());
                }
                Ok(())
            }
            (
                Self::WebRouting {
                    scope,
                    snapshot,
                    shop_edit_admitted,
                },
                ChannelHomepageCommand::WebRouting {
                    segment,
                    blog_segment,
                    forum_segment,
                    hide_locale_prefix,
                    ..
                },
            ) => {
                if scope.channel_id != channel
                    || scope.target_id != target
                    || !scope.locales.iter().any(|l| l == locale)
                    || !revision_ok(snapshot.revision)
                {
                    return Err(invalid_receipt());
                }
                snapshot
                    .validate(tenant_id, scope)
                    .map_err(|_| invalid_receipt())?;
                let row = snapshot
                    .routes
                    .iter()
                    .find(|row| row.locale == locale)
                    .ok_or_else(invalid_receipt)?;
                let matches_edit =
                    |requested: &Option<String>, current: &Option<String>, default: &str| {
                        requested.as_ref().is_none_or(|raw| {
                            if raw.trim().is_empty() {
                                current.is_none()
                            } else {
                                super::normalize_section_segment(raw, &scope.locales, default)
                                    .is_some_and(|canonical| current.as_deref() == Some(&canonical))
                            }
                        })
                    };
                if &snapshot.hide_locale_prefix != hide_locale_prefix
                    || (*shop_edit_admitted
                        && !matches_edit(
                            segment,
                            &row.explicit_shop_segment,
                            super::DEFAULT_SHOP_SEGMENT,
                        ))
                    || !matches_edit(
                        blog_segment,
                        &row.explicit_blog_segment,
                        super::DEFAULT_BLOG_SEGMENT,
                    )
                    || !matches_edit(
                        forum_segment,
                        &row.explicit_forum_segment,
                        super::DEFAULT_FORUM_SEGMENT,
                    )
                {
                    return Err(invalid_receipt());
                }
                Ok(())
            }
            _ => Err(invalid_receipt()),
        }
    }
}
