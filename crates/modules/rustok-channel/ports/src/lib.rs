/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::{collections::BTreeSet, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortContext, PortError};
use uuid::Uuid;

mod active_identity;
mod active_selection;
mod admin_options;
mod homepage_read;
#[cfg(feature = "embedded-read")]
mod index_identity_transaction;
mod locale_prefix;
mod public_module;
mod public_options;
#[cfg(feature = "embedded-read")]
mod reference_read;
mod section_routes;
mod shop_routes;
mod stored_admission;
mod write_reference;

pub use active_identity::{CHANNEL_ACTIVE_IDENTITY_READ_CLAIM, ChannelActiveIdentityReadPort};
pub use active_selection::{
    ActiveChannelSelection, ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM,
    ChannelSelection, normalize_channel_selection_slug,
};

pub use admin_options::{
    AdminChannelOption, CHANNEL_ADMIN_OPTIONS_READ_CLAIM, ChannelAdminOptionsReadPort,
};

pub use locale_prefix::{CHANNEL_LOCALE_PREFIX_READ_CLAIM, ChannelLocalePrefixReadPort};

#[cfg(feature = "embedded-read")]
pub use public_module::ChannelPublicModuleTransactionReadPort;
pub use public_module::{
    CHANNEL_PUBLIC_MODULE_READ_CLAIM, ChannelPublicModuleReadPort, ChannelPublicModuleSelector,
    ChannelStorefrontModuleAdmissionPort, ReadChannelPublicModule, StorefrontModuleRequestChannel,
};

pub use public_options::{
    ActiveChannelOption, CHANNEL_PUBLIC_OPTIONS_READ_CLAIM, ChannelPublicOptionsReadPort,
};

pub use homepage_read::{
    CHANNEL_HOMEPAGE_READ_CLAIM, ChannelHomepageAssignment, ChannelHomepageReadPort,
    ChannelHomepageSelection, ChannelHomepageSlot,
};
#[cfg(feature = "embedded-read")]
pub use index_identity_transaction::ChannelIndexIdentityTransactionReadPort;
#[cfg(feature = "embedded-read")]
pub use reference_read::{
    ChannelReferenceConnection, ChannelReferenceReadError, ChannelReferenceReadPort,
};
pub use section_routes::{
    CHANNEL_SECTION_ROUTES_READ_CLAIM, ChannelSectionAliases, ChannelSectionRoutesReadPort,
    DEFAULT_BLOG_SEGMENT, DEFAULT_FORUM_SEGMENT,
};
pub use shop_routes::{
    CHANNEL_SHOP_ROUTES_READ_CLAIM, ChannelShopLocaleRoute, ChannelShopRoutes,
    ChannelShopRoutesReadPort,
};
pub use stored_admission::{
    CHANNEL_STORED_ADMISSION_CLAIM, StoredChannelAdmission, StoredChannelAdmissionPort,
};
pub use write_reference::ChannelIdentity;
#[cfg(feature = "embedded-write")]
pub use write_reference::{ChannelWriteReferenceError, ChannelWriteReferencePort};

#[cfg(feature = "postgres-projection")]
pub mod postgres_projection;

#[cfg(any(feature = "grpc-client", feature = "grpc-server"))]
pub mod grpc;

pub const CHANNEL_INDEX_IDENTITY_READ_CLAIM: &str = "channel:index_identity:read";
pub const MAX_CHANNEL_INDEX_IDENTITIES: usize = 1024;
pub const MAX_CHANNEL_INDEX_SLUGS: usize = 1024;
pub const MAX_CHANNEL_INDEX_SLUG_BYTES: usize = 100;
pub const MAX_CHANNEL_INDEX_READ_DEADLINE: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelIndexIdentitySelector {
    GenerationOnly,
    All,
    Slugs(Vec<String>),
}

impl ChannelIndexIdentitySelector {
    pub fn validate(&self) -> Result<(), PortError> {
        let Self::Slugs(slugs) = self else {
            return Ok(());
        };
        let mut seen = BTreeSet::new();
        if slugs.is_empty()
            || slugs.len() > MAX_CHANNEL_INDEX_SLUGS
            || slugs.iter().any(|slug| {
                slug.is_empty()
                    || slug.len() > MAX_CHANNEL_INDEX_SLUG_BYTES
                    || slug.trim() != slug
                    || slug.contains('\0')
                    || slug.bytes().any(|byte| byte.is_ascii_uppercase())
                    || !seen.insert(slug)
            })
        {
            return Err(PortError::validation(
                "channel.index_identity_selector_invalid",
                "Channel identity slugs must be unique, ASCII-lowercased, NUL-free and within the selector bounds",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelIndexIdentitySnapshot {
    pub tenant_id: Uuid,
    pub generation: u64,
    pub channel_ids: Vec<Uuid>,
}

impl ChannelIndexIdentitySnapshot {
    /// Validate the owner response against the original request, including
    /// the empty-membership invariant of a generation-only observation.
    pub fn validate_for(
        &self,
        tenant_id: Uuid,
        selector: &ChannelIndexIdentitySelector,
    ) -> Result<(), PortError> {
        let limit = match selector {
            ChannelIndexIdentitySelector::GenerationOnly => 0,
            _ => MAX_CHANNEL_INDEX_IDENTITIES,
        };
        if self.tenant_id != tenant_id
            || tenant_id.is_nil()
            || self.generation > i64::MAX as u64
            || self.channel_ids.len() > limit
            || (!self.channel_ids.is_empty() && self.generation == 0)
            || self.channel_ids.iter().any(Uuid::is_nil)
            || self.channel_ids.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(PortError::invariant_violation(
                "channel.index_identity_snapshot_invalid",
                "Invalid Channel identity snapshot",
            ));
        }
        Ok(())
    }
}

pub fn channel_index_read_scope(context: &PortContext) -> Result<(Uuid, Duration), PortError> {
    context.require_read_semantics()?;
    if context.actor.kind != PortActorKind::Service
        || context.actor.id.trim().is_empty()
        || !context
            .claims
            .iter()
            .any(|claim| claim == CHANNEL_INDEX_IDENTITY_READ_CLAIM)
    {
        return Err(PortError::forbidden(
            "channel.index_identity_forbidden",
            "Channel identity snapshots require the dedicated service grant",
        ));
    }
    let id = context
        .tenant_id
        .parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "channel.index_identity_tenant_invalid",
                "Channel identity reads require a non-nil tenant UUID",
            )
        })?;
    let deadline = Duration::from_millis(context.deadline_ms.unwrap_or_default());
    if deadline > MAX_CHANNEL_INDEX_READ_DEADLINE {
        return Err(PortError::validation(
            "channel.index_identity_deadline_invalid",
            "Channel identity read deadline exceeds 30 seconds",
        ));
    }
    Ok((id, deadline))
}

/// Reads a tenant generation and matching identities as one owner observation.
/// Inactive Channels are identity members. The generation is zero before any identity history.
#[async_trait]
pub trait ChannelIndexIdentityReadPort: Send + Sync {
    async fn read_index_identity(
        &self,
        context: PortContext,
        selector: ChannelIndexIdentitySelector,
    ) -> Result<ChannelIndexIdentitySnapshot, PortError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{PortActor, PortErrorKind};

    #[test]
    fn identity_scope_requires_the_service_claim_and_nonblank_actor() {
        let tenant = Uuid::new_v4();
        let valid = PortContext::new(
            tenant.to_string(),
            PortActor::service("consumer"),
            "und",
            "correlation",
        )
        .with_claim(CHANNEL_INDEX_IDENTITY_READ_CLAIM)
        .with_deadline(Duration::from_secs(1));
        assert!(channel_index_read_scope(&valid).is_ok());
        let mut no_claim = valid.clone();
        no_claim.claims.clear();
        let mut blank_actor = valid.clone();
        blank_actor.actor = PortActor::service(" ");
        let mut user = valid;
        user.actor = PortActor::user("consumer");
        for context in [no_claim, blank_actor, user] {
            assert_eq!(
                channel_index_read_scope(&context).unwrap_err().kind,
                PortErrorKind::Forbidden
            );
        }
    }

    #[test]
    fn identity_selector_rejects_malformed_slugs_before_owner_io() {
        for slugs in [
            vec![],
            vec![String::new()],
            vec![" web".to_owned()],
            vec!["WEB".to_owned()],
            vec!["web\0".to_owned()],
            vec!["web".to_owned(), "web".to_owned()],
            vec!["x".repeat(MAX_CHANNEL_INDEX_SLUG_BYTES + 1)],
            vec!["я".repeat(MAX_CHANNEL_INDEX_SLUG_BYTES / 2 + 1)],
        ] {
            let error = ChannelIndexIdentitySelector::Slugs(slugs)
                .validate()
                .unwrap_err();
            assert_eq!(error.kind, PortErrorKind::Validation);
            assert_eq!(error.code, "channel.index_identity_selector_invalid");
        }
        for slugs in [
            vec!["web".to_owned(), "mobile".to_owned()],
            vec!["x".repeat(MAX_CHANNEL_INDEX_SLUG_BYTES)],
            vec!["канал".to_owned()],
        ] {
            assert!(
                ChannelIndexIdentitySelector::Slugs(slugs)
                    .validate()
                    .is_ok()
            );
        }
        assert!(ChannelIndexIdentitySelector::All.validate().is_ok());
        assert!(
            ChannelIndexIdentitySelector::GenerationOnly
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn identity_snapshot_validates_tenant_generation_order_and_selector() {
        let tenant = Uuid::new_v4();
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        let snapshot = ChannelIndexIdentitySnapshot {
            tenant_id: tenant,
            generation: 1,
            channel_ids: vec![first, second],
        };
        assert!(
            snapshot
                .validate_for(tenant, &ChannelIndexIdentitySelector::All)
                .is_ok()
        );
        assert!(
            snapshot
                .validate_for(tenant, &ChannelIndexIdentitySelector::GenerationOnly)
                .is_err()
        );
        assert!(
            snapshot
                .validate_for(Uuid::new_v4(), &ChannelIndexIdentitySelector::All)
                .is_err()
        );
        for invalid in [
            ChannelIndexIdentitySnapshot {
                generation: 0,
                ..snapshot.clone()
            },
            ChannelIndexIdentitySnapshot {
                channel_ids: vec![second, first],
                ..snapshot.clone()
            },
            ChannelIndexIdentitySnapshot {
                channel_ids: vec![first, first],
                ..snapshot.clone()
            },
            ChannelIndexIdentitySnapshot {
                channel_ids: vec![Uuid::nil()],
                ..snapshot.clone()
            },
        ] {
            assert!(
                invalid
                    .validate_for(tenant, &ChannelIndexIdentitySelector::All)
                    .is_err()
            );
        }
    }
}
