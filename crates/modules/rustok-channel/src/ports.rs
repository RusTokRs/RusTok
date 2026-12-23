use async_trait::async_trait;
use rustok_channel_ports::{
    ActiveChannelOption, AdminChannelOption, CHANNEL_ACTIVE_IDENTITY_READ_CLAIM,
    CHANNEL_ADMIN_OPTIONS_READ_CLAIM, CHANNEL_LOCALE_PREFIX_READ_CLAIM,
    CHANNEL_PUBLIC_OPTIONS_READ_CLAIM, ChannelActiveIdentityReadPort, ChannelAdminOptionsReadPort,
    ChannelLocalePrefixReadPort, ChannelPublicOptionsReadPort,
};
use rustok_channel_ports::{
    ActiveChannelSelection, ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM,
    ChannelSelection, normalize_channel_selection_slug,
};
use rustok_channel_ports::{
    CHANNEL_SECTION_ROUTES_READ_CLAIM, CHANNEL_SHOP_ROUTES_READ_CLAIM, ChannelSectionAliases,
    ChannelSectionRoutesReadPort, ChannelShopRoutes, ChannelShopRoutesReadPort,
    DEFAULT_BLOG_SEGMENT, DEFAULT_FORUM_SEGMENT,
};
use rustok_channel_ports::{
    ChannelIdentity, ChannelReferenceConnection, ChannelReferenceReadError,
    ChannelReferenceReadPort, ChannelWriteReferenceError, ChannelWriteReferencePort,
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use rustok_api::{PortActor, PortCallPolicy, PortContext, PortError, PortErrorKind};

use crate::{
    dto::ChannelDetailResponse,
    services::channel_service::{ChannelLookupSelector, normalize_channel_slug},
};

/// Transport-neutral selector for channel read-projection consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelReadSelector {
    Id(Uuid),
    Slug(String),
    HostTargetValue(String),
    Default,
}

/// Transport-neutral request for channel read-projection consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelReadRequest {
    pub selector: ChannelReadSelector,
    pub include_inactive: bool,
}

/// Transport-neutral request for tenant channel list consumers.
/// Pages are one-based, with 1–250 channels per page and a signed 64-bit offset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelListRequest {
    pub page: u64,
    pub per_page: u64,
    pub include_inactive: bool,
}

/// A paginated tenant channel-read projection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelListProjectionPage {
    pub items: Vec<ChannelReadProjection>,
    pub total: u64,
}

/// Transport-neutral channel detail projection exposed by the channel owner module.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelReadProjection {
    pub detail: ChannelDetailResponse,
}

/// Build the owner-controlled in-process channel read adapter for direct module composition.
pub fn in_process_channel_read_port(
    db: sea_orm::DatabaseConnection,
) -> std::sync::Arc<dyn ChannelReadPort> {
    std::sync::Arc::new(crate::ChannelService::new(db))
}

/// Build the owner-controlled adapter for active Channel identity checks.
pub fn in_process_active_identity_read_port(
    db: sea_orm::DatabaseConnection,
) -> std::sync::Arc<dyn ChannelActiveIdentityReadPort> {
    std::sync::Arc::new(crate::ChannelService::new(db))
}

#[async_trait]
impl ChannelActiveIdentityReadPort for crate::ChannelService {
    async fn is_channel_active(
        &self,
        context: PortContext,
        channel_id: Uuid,
    ) -> Result<bool, PortError> {
        context.require_read_semantics()?;
        if context.actor.kind != rustok_api::PortActorKind::Service
            || context.actor.id.trim().is_empty()
            || !context
                .claims
                .iter()
                .any(|claim| claim == CHANNEL_ACTIVE_IDENTITY_READ_CLAIM)
        {
            return Err(PortError::forbidden(
                "channel.active_identity_forbidden",
                "Active Channel identity reads require the dedicated service grant",
            ));
        }
        let tenant_id = parse_tenant_id(&context)?;
        let budget = deadline_budget(&context);
        if channel_id.is_nil() || budget > std::time::Duration::from_secs(30) {
            return Err(PortError::validation(
                "channel.active_identity_request_invalid",
                "Active Channel identity requires a non-nil ID and a deadline within 30 seconds",
            ));
        }
        match within_deadline(
            budget,
            self.ensure_channel_for_tenant(tenant_id, channel_id),
        )
        .await
        {
            Ok(channel) => Ok(channel.is_active),
            Err(error) if error.kind == PortErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// Build the owner-controlled adapter for the storefront language URL policy.
pub fn in_process_locale_prefix_read_port(
    db: sea_orm::DatabaseConnection,
) -> std::sync::Arc<dyn ChannelLocalePrefixReadPort> {
    std::sync::Arc::new(crate::ChannelService::new(db))
}

#[async_trait]
impl ChannelLocalePrefixReadPort for crate::ChannelService {
    async fn hide_locale_prefix(
        &self,
        context: PortContext,
        selected: &rustok_api::ChannelContext,
    ) -> Result<Option<bool>, PortError> {
        context.require_read_semantics()?;
        if context.actor.kind != rustok_api::PortActorKind::Service
            || context.actor.id.trim().is_empty()
            || !context
                .claims
                .iter()
                .any(|claim| claim == CHANNEL_LOCALE_PREFIX_READ_CLAIM)
        {
            return Err(PortError::forbidden(
                "channel.locale_prefix_forbidden",
                "Channel locale prefix reads require the dedicated service grant",
            ));
        }
        let tenant_id = parse_tenant_id(&context)?;
        let budget = deadline_budget(&context);
        if selected.id.is_nil() || budget > std::time::Duration::from_secs(30) {
            return Err(PortError::validation(
                "channel.locale_prefix_request_invalid",
                "Channel locale prefix requires a non-nil ID and a deadline within 30 seconds",
            ));
        }
        let routing = bounded_channel_read(
            budget,
            self.storefront_homepage_web_routing(tenant_id, selected),
            map_channel_error,
        )
        .await?;
        Ok(routing.hide_locale_prefix)
    }
}

pub fn in_process_section_routes_read_port(
    db: sea_orm::DatabaseConnection,
) -> std::sync::Arc<dyn ChannelSectionRoutesReadPort> {
    std::sync::Arc::new(crate::ChannelService::new(db))
}

#[async_trait]
impl ChannelSectionRoutesReadPort for crate::ChannelService {
    async fn read_section_aliases(
        &self,
        context: PortContext,
        selected: &rustok_api::ChannelContext,
        locales: &[String],
    ) -> Result<Vec<ChannelSectionAliases>, PortError> {
        context.require_read_semantics()?;
        if context.actor.kind != rustok_api::PortActorKind::Service
            || context.actor.id.trim().is_empty()
            || !context
                .claims
                .iter()
                .any(|claim| claim == CHANNEL_SECTION_ROUTES_READ_CLAIM)
        {
            return Err(PortError::forbidden(
                "channel.section_routes_forbidden",
                "Channel section routes require the dedicated service grant",
            ));
        }
        let tenant_id = parse_tenant_id(&context)?;
        let budget = deadline_budget(&context);
        if selected.id.is_nil()
            || !matches!(selected.target_type.as_deref(), None | Some("web_domain"))
            || budget > std::time::Duration::from_secs(30)
        {
            return Err(PortError::validation(
                "channel.section_routes_request_invalid",
                "Channel section routes require Web scope and a deadline within 30 seconds",
            ));
        }
        let routing = bounded_channel_read(
            budget,
            self.storefront_homepage_web_routing(tenant_id, selected),
            map_channel_error,
        )
        .await?;
        Ok(locales
            .iter()
            .map(|locale| {
                let blog = routing.blog_segment(locale, locales);
                let forum = routing.forum_segment(locale, locales);
                ChannelSectionAliases {
                    locale: locale.clone(),
                    blog_segment: (blog != DEFAULT_BLOG_SEGMENT).then_some(blog),
                    forum_segment: (forum != DEFAULT_FORUM_SEGMENT).then_some(forum),
                }
            })
            .collect())
    }
}

pub fn in_process_shop_routes_read_port(
    db: sea_orm::DatabaseConnection,
) -> std::sync::Arc<dyn ChannelShopRoutesReadPort> {
    std::sync::Arc::new(crate::ChannelService::new(db))
}

#[async_trait]
impl ChannelShopRoutesReadPort for crate::ChannelService {
    async fn read_shop_routes(
        &self,
        context: PortContext,
        selected: Option<&rustok_api::ChannelContext>,
        locales: &[String],
    ) -> Result<ChannelShopRoutes, PortError> {
        context.require_read_semantics()?;
        if context.actor.kind != rustok_api::PortActorKind::Service
            || context.actor.id.trim().is_empty()
            || !context
                .claims
                .iter()
                .any(|claim| claim == CHANNEL_SHOP_ROUTES_READ_CLAIM)
        {
            return Err(PortError::forbidden(
                "channel.shop_routes_forbidden",
                "Channel Shop routes require the dedicated service grant",
            ));
        }
        let tenant_id = parse_tenant_id(&context)?;
        let budget = deadline_budget(&context);
        if selected.is_some_and(|channel| channel.id.is_nil())
            || budget > std::time::Duration::from_secs(30)
        {
            return Err(PortError::validation(
                "channel.shop_routes_request_invalid",
                "Channel Shop routes require a valid selection and a deadline within 30 seconds",
            ));
        }
        bounded_channel_read(
            budget,
            self.read_shop_route_projection(tenant_id, selected, locales),
            map_channel_error,
        )
        .await
    }
}

/// Build the owner-controlled adapter for storefront Channel selectors.
pub fn in_process_public_options_read_port(
    db: sea_orm::DatabaseConnection,
) -> std::sync::Arc<dyn ChannelPublicOptionsReadPort> {
    std::sync::Arc::new(crate::ChannelService::new(db))
}

#[async_trait]
impl ChannelPublicOptionsReadPort for crate::ChannelService {
    async fn list_active_channel_options(
        &self,
        context: PortContext,
    ) -> Result<Vec<ActiveChannelOption>, PortError> {
        context.require_read_semantics()?;
        if context.actor.kind != rustok_api::PortActorKind::Service
            || context.actor.id.trim().is_empty()
            || !context
                .claims
                .iter()
                .any(|claim| claim == CHANNEL_PUBLIC_OPTIONS_READ_CLAIM)
        {
            return Err(PortError::forbidden(
                "channel.public_options_forbidden",
                "Channel options require the dedicated service grant",
            ));
        }
        let tenant_id = parse_tenant_id(&context)?;
        let budget = deadline_budget(&context);
        if budget > std::time::Duration::from_secs(30) {
            return Err(PortError::validation(
                "channel.public_options_deadline_invalid",
                "Channel options deadline exceeds 30 seconds",
            ));
        }
        let options = bounded_channel_read(
            budget,
            self.list_channel_options(tenant_id, false),
            project_channel_error,
        )
        .await?;
        Ok(options
            .into_iter()
            .map(|channel| ActiveChannelOption {
                id: channel.id,
                slug: channel.slug,
                name: channel.name,
                is_default: channel.is_default,
            })
            .collect())
    }
}

/// Build the owner-controlled adapter for authenticated Channel selectors.
pub fn in_process_admin_options_read_port(
    db: sea_orm::DatabaseConnection,
) -> std::sync::Arc<dyn ChannelAdminOptionsReadPort> {
    std::sync::Arc::new(crate::ChannelService::new(db))
}

#[async_trait]
impl ChannelAdminOptionsReadPort for crate::ChannelService {
    async fn list_admin_channel_options(
        &self,
        context: PortContext,
    ) -> Result<Vec<AdminChannelOption>, PortError> {
        context.require_read_semantics()?;
        if context.actor.kind != rustok_api::PortActorKind::User
            || !context
                .actor
                .id
                .parse::<Uuid>()
                .is_ok_and(|id| !id.is_nil())
            || !context
                .claims
                .iter()
                .any(|claim| claim == CHANNEL_ADMIN_OPTIONS_READ_CLAIM)
        {
            return Err(PortError::forbidden(
                "channel.admin_options_forbidden",
                "Channel admin options require a trusted user and the dedicated grant",
            ));
        }
        let tenant_id = parse_tenant_id(&context)?;
        let budget = deadline_budget(&context);
        if budget > std::time::Duration::from_secs(30) {
            return Err(PortError::validation(
                "channel.admin_options_deadline_invalid",
                "Channel admin options deadline exceeds 30 seconds",
            ));
        }
        let options = bounded_channel_read(
            budget,
            self.list_channel_options(tenant_id, true),
            project_channel_error,
        )
        .await?;
        Ok(options
            .into_iter()
            .map(|channel| AdminChannelOption {
                id: channel.id,
                slug: channel.slug,
                name: channel.name,
                is_active: channel.is_active,
                is_default: channel.is_default,
            })
            .collect())
    }
}

pub fn in_process_active_selection_port(
    db: sea_orm::DatabaseConnection,
) -> std::sync::Arc<dyn ActiveChannelSelectionPort> {
    std::sync::Arc::new(crate::ChannelService::new(db))
}

#[async_trait]
impl ActiveChannelSelectionPort for crate::ChannelService {
    async fn resolve_active_selection(
        &self,
        context: PortContext,
        selector: ChannelSelection,
    ) -> Result<ActiveChannelSelection, PortError> {
        use crate::entities::channel;

        context.require_read_semantics()?;
        if context.actor.kind != rustok_api::PortActorKind::Service
            || context.actor.id.trim().is_empty()
            || !context
                .claims
                .iter()
                .any(|claim| claim == CHANNEL_ACTIVE_SELECTION_CLAIM)
        {
            return Err(PortError::forbidden(
                "channel.active_selection_forbidden",
                "Active Channel selection requires the dedicated service grant",
            ));
        }
        let tenant_id = parse_tenant_id(&context)?;
        let budget = deadline_budget(&context);
        let (id, slug) = match selector {
            ChannelSelection::Id(id) => (Some(id), None),
            ChannelSelection::Slug(slug) => (None, Some(normalize_channel_selection_slug(&slug)?)),
            ChannelSelection::IdAndSlug { id, slug } => {
                (Some(id), Some(normalize_channel_selection_slug(&slug)?))
            }
        };
        if id.is_some_and(|id| id.is_nil()) || budget > std::time::Duration::from_secs(30) {
            return Err(PortError::validation(
                "channel.active_selection_invalid",
                "Active Channel selection requires a non-nil ID and a deadline within 30 seconds",
            ));
        }

        let query = channel::Entity::find()
            .select_only()
            .columns([channel::Column::Id, channel::Column::Slug])
            .filter(channel::Column::TenantId.eq(tenant_id))
            .filter(channel::Column::IsActive.eq(true));
        let query = if let Some(id) = id {
            query.filter(channel::Column::Id.eq(id))
        } else if let Some(slug) = slug.as_deref() {
            query.filter(channel::Column::Slug.eq(slug))
        } else {
            return Err(PortError::validation(
                "channel.active_selection_invalid",
                "Channel selector is required",
            ));
        };
        let (id, stored_slug) = bounded_channel_read(
            budget,
            async { Ok(query.into_tuple::<(Uuid, String)>().one(&self.db).await?) },
            project_channel_error,
        )
        .await?
        .ok_or_else(|| {
            PortError::not_found(
                "channel.not_found",
                "The selected channel is not available in this tenant",
            )
        })?;
        if id.is_nil() {
            return Err(PortError::invariant_violation(
                "channel.projection_invalid",
                "The Channel owner returned a nil channel ID",
            ));
        }
        let canonical_slug = normalize_channel_selection_slug(&stored_slug).map_err(|_| {
            PortError::invariant_violation(
                "channel.projection_invalid",
                "The Channel owner returned an invalid channel slug",
            )
        })?;
        if slug
            .as_ref()
            .is_some_and(|requested| requested != &canonical_slug)
        {
            return Err(PortError::validation(
                "channel.selector_mismatch",
                "Channel ID and slug must identify the same channel",
            ));
        }
        Ok(ActiveChannelSelection {
            tenant_id,
            id,
            slug: canonical_slug,
        })
    }
}

/// Embedded Channel reference reader using the caller's exact storage view.
/// Co-located native reference participants and portable active-selection reader.
/// Host composition selects them together; only the active-selection contract
/// can be replaced with an independently proven remote adapter.
pub fn in_process_channel_reference_runtime(
    db: sea_orm::DatabaseConnection,
) -> (
    std::sync::Arc<dyn ChannelReferenceReadPort>,
    std::sync::Arc<dyn ChannelWriteReferencePort>,
    std::sync::Arc<dyn ActiveChannelSelectionPort>,
) {
    (
        in_process_channel_reference_read_port(),
        in_process_channel_write_reference_port(),
        in_process_active_selection_port(db),
    )
}

pub fn in_process_channel_reference_read_port() -> std::sync::Arc<dyn ChannelReferenceReadPort> {
    std::sync::Arc::new(EmbeddedChannelReferenceRead)
}

struct EmbeddedChannelReferenceRead;

#[async_trait]
impl ChannelReferenceReadPort for EmbeddedChannelReferenceRead {
    async fn read_channel_reference(
        &self,
        connection: ChannelReferenceConnection<'_>,
        tenant_id: Uuid,
        selector: ChannelSelection,
    ) -> Result<ChannelIdentity, ChannelReferenceReadError> {
        use crate::{ChannelError, ChannelService};

        let (id, slug) = match &selector {
            ChannelSelection::Id(id) => (Some(*id), None),
            ChannelSelection::Slug(slug) => (None, Some(slug.as_str())),
            ChannelSelection::IdAndSlug { id, slug } => (Some(*id), Some(slug.as_str())),
        };
        if slug.is_some_and(|slug| slug.trim().is_empty()) {
            return Err(ChannelReferenceReadError::InvalidReference(
                "Channel reference requires a non-empty slug".into(),
            ));
        }
        let result = match connection {
            ChannelReferenceConnection::Connection(conn) => {
                ChannelService::resolve_channel_identity_in_conn(conn, tenant_id, id, slug).await
            }
            ChannelReferenceConnection::Transaction(txn) => {
                ChannelService::resolve_channel_identity_in_conn(txn, tenant_id, id, slug).await
            }
        };
        result
            .map_err(|error| match error {
                ChannelError::Database(error) => ChannelReferenceReadError::Storage(error),
                ChannelError::Validation(message) => {
                    ChannelReferenceReadError::InvalidReference(message)
                }
                other => ChannelReferenceReadError::InvalidReference(other.to_string()),
            })?
            .ok_or_else(|| {
                ChannelReferenceReadError::InvalidReference("Channel reference is missing".into())
            })
    }
}

/// Embedded Channel participant in a caller-owned database transaction.
pub fn in_process_channel_write_reference_port() -> std::sync::Arc<dyn ChannelWriteReferencePort> {
    std::sync::Arc::new(EmbeddedChannelWriteReference)
}

struct EmbeddedChannelWriteReference;

#[async_trait]
impl ChannelWriteReferencePort for EmbeddedChannelWriteReference {
    async fn lock_channel_reference(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        selector: ChannelSelection,
    ) -> Result<ChannelIdentity, ChannelWriteReferenceError> {
        use crate::ChannelError;

        let (id, slug) = match &selector {
            ChannelSelection::Id(id) => (Some(*id), None),
            ChannelSelection::Slug(slug) => (None, Some(slug.as_str())),
            ChannelSelection::IdAndSlug { id, slug } => (Some(*id), Some(slug.as_str())),
        };
        if slug.is_some_and(|slug| slug.trim().is_empty()) {
            return Err(ChannelWriteReferenceError::InvalidReference(
                "Channel write reference requires a non-empty slug".into(),
            ));
        }
        crate::ChannelService::resolve_channel_identity_for_write_in_tx(
            transaction,
            tenant_id,
            id,
            slug,
        )
        .await
        .map_err(|error| match error {
            ChannelError::Conflict(message) => {
                ChannelWriteReferenceError::RetryTransaction(message)
            }
            ChannelError::Database(error) => ChannelWriteReferenceError::Storage(error),
            ChannelError::Validation(message) => {
                ChannelWriteReferenceError::InvalidReference(message)
            }
            other => ChannelWriteReferenceError::InvalidReference(other.to_string()),
        })?
        .ok_or_else(|| {
            ChannelWriteReferenceError::InvalidReference(
                "Channel write reference is missing".into(),
            )
        })
    }
}

/// Transport-neutral owner boundary for channel read projections.
/// Only trusted host-admitted contexts may invoke these internal projections.
/// The complete detail includes owner configuration; callers must not expose it
/// as a public directory. Reads require a nonzero deadline up to 30 seconds.
#[async_trait]
pub trait ChannelReadPort: Send + Sync {
    async fn read_channel(
        &self,
        context: PortContext,
        request: ChannelReadRequest,
    ) -> Result<Option<ChannelReadProjection>, PortError>;

    /// Resolve an explicitly saved ID/slug pair through the selected owner provider.
    /// No selectors means global scope, not `Default` or `context.channel`. A supplied
    /// selector must identify an active channel; omission never follows lookup failure.
    async fn read_selected_channel(
        &self,
        context: PortContext,
        channel_id: Option<Uuid>,
        channel_slug: Option<String>,
    ) -> Result<Option<ChannelReadProjection>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_tenant_id(&context)?;
        let budget = projection_deadline_budget(&context)?;
        if tenant_id.is_nil() || channel_id.is_some_and(|id| id.is_nil()) {
            return Err(PortError::validation(
                "channel.selector_invalid",
                "Channel selection requires non-nil identities",
            ));
        }
        let channel_slug = channel_slug
            .as_deref()
            .map(validate_slug_selector)
            .transpose()?;
        let selector = channel_id
            .map(ChannelReadSelector::Id)
            .or_else(|| channel_slug.clone().map(ChannelReadSelector::Slug));
        let Some(selector) = selector else {
            return Ok(None);
        };
        let mut projection = tokio::time::timeout(
            budget,
            self.read_channel(
                context,
                ChannelReadRequest {
                    selector,
                    include_inactive: false,
                },
            ),
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "port.deadline_exceeded",
                "channel read port call exceeded the caller's deadline budget",
            )
        })??
        .ok_or_else(|| {
            PortError::not_found(
                "channel.not_found",
                "The selected channel is not available in this tenant",
            )
        })?;
        ensure_tenant_scope(tenant_id, &projection.detail)?;
        let channel = &mut projection.detail.channel;
        let slug = normalize_channel_slug(&channel.slug).map_err(|_| {
            PortError::invariant_violation(
                "channel.projection_invalid",
                "The Channel owner returned an invalid channel slug",
            )
        })?;
        if channel.id.is_nil() || !channel.is_active || !channel.status.is_active() {
            return Err(PortError::invariant_violation(
                "channel.projection_invalid",
                "The Channel owner returned an inconsistent active identity",
            ));
        }
        if channel_id.is_some_and(|id| id != channel.id)
            || channel_slug
                .as_ref()
                .is_some_and(|requested| requested != &slug)
        {
            return Err(PortError::validation(
                "channel.selector_mismatch",
                "Channel ID and slug must identify the same channel",
            ));
        }
        channel.slug = slug;
        Ok(Some(projection))
    }

    async fn list_channels_for_tenant(
        &self,
        context: PortContext,
        request: ChannelListRequest,
    ) -> Result<ChannelListProjectionPage, PortError>;
}

#[async_trait]
impl ChannelReadPort for crate::ChannelService {
    async fn read_channel(
        &self,
        context: PortContext,
        request: ChannelReadRequest,
    ) -> Result<Option<ChannelReadProjection>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let budget = projection_deadline_budget(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        let service = match rustok_api::RuntimeLocale::new(&context.locale) {
            Ok(locale) => self.clone().with_effective_locale(locale),
            Err(_) => self.clone(),
        };
        validate_channel_read_request(&request)?;

        let detail = match request.selector {
            ChannelReadSelector::Id(channel_id) => within_deadline(
                budget,
                service.lookup_channel_detail(
                    tenant_id,
                    ChannelLookupSelector::Id(channel_id),
                    request.include_inactive,
                ),
            )
            .await?
            .into_detail(),
            ChannelReadSelector::Slug(slug) => within_deadline(
                budget,
                service.lookup_channel_detail(
                    tenant_id,
                    ChannelLookupSelector::Slug(&slug),
                    request.include_inactive,
                ),
            )
            .await?
            .into_detail(),
            ChannelReadSelector::HostTargetValue(target_value) => {
                within_deadline(
                    budget,
                    service.get_channel_by_host_target_value(tenant_id, &target_value),
                )
                .await?
            }
            ChannelReadSelector::Default => {
                within_deadline(budget, service.get_default_channel(tenant_id)).await?
            }
        };

        let Some(detail) = detail else {
            return Ok(None);
        };
        ensure_tenant_scope(tenant_id, &detail)?;
        if !request.include_inactive && !detail.channel.is_active {
            return Ok(None);
        }
        Ok(Some(ChannelReadProjection { detail }))
    }

    async fn list_channels_for_tenant(
        &self,
        context: PortContext,
        request: ChannelListRequest,
    ) -> Result<ChannelListProjectionPage, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let budget = projection_deadline_budget(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        let service = match rustok_api::RuntimeLocale::new(&context.locale) {
            Ok(locale) => self.clone().with_effective_locale(locale),
            Err(_) => self.clone(),
        };
        crate::services::validate_channel_page(request.page, request.per_page)
            .map_err(|message| PortError::validation("channel.pagination_invalid", message))?;
        let (items, total) = within_deadline(
            budget,
            service.list_channel_details_page(
                tenant_id,
                request.page,
                request.per_page,
                request.include_inactive,
            ),
        )
        .await?;
        for detail in &items {
            ensure_tenant_scope(tenant_id, detail)?;
            if !request.include_inactive && !detail.channel.is_active {
                return Err(PortError::invariant_violation(
                    "channel.projection_invalid",
                    "The Channel owner returned an inactive row for an active-only list",
                ));
            }
        }
        Ok(ChannelListProjectionPage {
            items: items
                .into_iter()
                .map(|detail| ChannelReadProjection { detail })
                .collect(),
            total,
        })
    }
}

/// Returns the caller's deadline budget for a port read.
///
/// The port advertises `deadline_required` and `require_policy(PortCallPolicy::read())`
/// already rejects a missing budget, so this only projects the validated value: the
/// lookup itself must also *stop* when the budget runs out, not just be preceded by
/// a presence check.
fn deadline_budget(context: &PortContext) -> std::time::Duration {
    std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default())
}

fn projection_deadline_budget(context: &PortContext) -> Result<std::time::Duration, PortError> {
    let budget = deadline_budget(context);
    if budget > std::time::Duration::from_secs(30) {
        return Err(PortError::validation(
            "channel.projection_deadline_invalid",
            "Channel projection deadline exceeds 30 seconds",
        ));
    }
    Ok(budget)
}

async fn within_deadline<T, F>(budget: std::time::Duration, future: F) -> Result<T, PortError>
where
    F: std::future::Future<Output = crate::ChannelResult<T>>,
{
    bounded_channel_read(budget, future, map_channel_error).await
}

async fn bounded_channel_read<T>(
    budget: std::time::Duration,
    future: impl std::future::Future<Output = crate::ChannelResult<T>>,
    map_error: fn(crate::ChannelError) -> PortError,
) -> Result<T, PortError> {
    match tokio::time::timeout(budget, future).await {
        Ok(result) => result.map_err(map_error),
        Err(_) => Err(PortError::timeout(
            "port.deadline_exceeded",
            "channel read port call exceeded the caller's deadline budget",
        )),
    }
}

pub(crate) fn parse_tenant_id(context: &PortContext) -> Result<Uuid, PortError> {
    let id = context.tenant_id.parse::<Uuid>().map_err(|_| {
        PortError::new(
            PortErrorKind::Validation,
            "channel.tenant_id_invalid",
            "channel read port requires a UUID tenant_id in context",
            false,
        )
    })?;
    if id.is_nil() {
        return Err(PortError::new(
            PortErrorKind::Validation,
            "channel.tenant_id_nil",
            "channel read port requires a non-nil UUID tenant_id in context",
            false,
        ));
    }
    Ok(id)
}

pub(crate) fn validate_slug_selector(raw: &str) -> Result<String, PortError> {
    if raw.trim().is_empty() {
        return Err(PortError::validation(
            "channel.slug_empty",
            "Channel selection requires a non-empty slug",
        ));
    }
    normalize_channel_slug(raw).map_err(|_| {
        PortError::validation(
            "channel.slug_invalid",
            "Channel selection requires a valid channel slug",
        )
    })
}

fn validate_channel_read_request(request: &ChannelReadRequest) -> Result<(), PortError> {
    match &request.selector {
        ChannelReadSelector::Id(id) if id.is_nil() => Err(PortError::new(
            PortErrorKind::Validation,
            "channel.id_nil",
            "channel read port requires a non-nil ID selector",
            false,
        )),
        ChannelReadSelector::Slug(slug) => validate_slug_selector(slug).map(|_| ()),
        ChannelReadSelector::HostTargetValue(value) if value.trim().is_empty() => {
            Err(PortError::new(
                PortErrorKind::Validation,
                "channel.host_target_empty",
                "channel read port requires a non-empty host target selector",
                false,
            ))
        }
        _ => Ok(()),
    }
}

fn ensure_tenant_scope(tenant_id: Uuid, detail: &ChannelDetailResponse) -> Result<(), PortError> {
    if detail.channel.tenant_id != tenant_id {
        return Err(PortError::new(
            PortErrorKind::NotFound,
            "channel.not_found",
            "channel read projection was not found for this tenant",
            false,
        ));
    }
    let channel_id = detail.channel.id;
    if channel_id.is_nil()
        || detail.channel.status.is_active() != detail.channel.is_active
        || detail
            .targets
            .iter()
            .any(|target| target.channel_id != channel_id || target.id.is_nil())
        || detail
            .module_bindings
            .iter()
            .any(|binding| binding.channel_id != channel_id || binding.id.is_nil())
        || detail.oauth_apps.iter().any(|binding| {
            binding.channel_id != channel_id || binding.id.is_nil() || binding.oauth_app_id.is_nil()
        })
    {
        return Err(PortError::invariant_violation(
            "channel.projection_invalid",
            "The Channel projection contains an invalid identity or unrelated child",
        ));
    }
    if let Some(resource) = &detail.translation_resource {
        let expected = crate::translation_target::name_translation_resource(
            crate::translation_journal::NameKind::Channel,
            channel_id,
        )?;
        if resource != &expected {
            return Err(PortError::invariant_violation(
                "channel.projection_invalid",
                "The Channel projection contains an unrelated translation identity",
            ));
        }
    }
    Ok(())
}

pub(crate) fn map_channel_error(error: crate::ChannelError) -> PortError {
    match &error {
        crate::ChannelError::Database(error) => {
            tracing::error!(error = ?error, "channel port storage operation failed");
        }
        crate::ChannelError::Serialization(error) => {
            tracing::error!(error = ?error, "channel port projection encoding failed");
        }
        _ => {}
    }
    project_channel_error(error)
}

// The public directory must not put database or serialization payloads in logs.
fn project_channel_error(error: crate::ChannelError) -> PortError {
    match error {
        crate::ChannelError::NotFound(_) => PortError::new(
            PortErrorKind::NotFound,
            "channel.not_found",
            "channel read projection was not found",
            false,
        ),
        crate::ChannelError::InactiveChannel(_) => PortError::new(
            PortErrorKind::NotFound,
            "channel.inactive",
            "channel read projection hides inactive channels unless explicitly requested",
            false,
        ),
        crate::ChannelError::Validation(message)
        | crate::ChannelError::InvalidTargetType(message)
        | crate::ChannelError::InvalidTargetValue(message)
        | crate::ChannelError::InvalidPolicyDefinition(message)
        | crate::ChannelError::InvalidPolicyOperation(message) => PortError::new(
            PortErrorKind::Validation,
            "channel.validation",
            message,
            false,
        ),
        crate::ChannelError::SlugAlreadyExists(message)
        | crate::ChannelError::TargetAlreadyExists(_, message)
        | crate::ChannelError::PolicySetSlugAlreadyExists(message)
        | crate::ChannelError::Conflict(message) => {
            PortError::new(PortErrorKind::Conflict, "channel.conflict", message, false)
        }
        crate::ChannelError::Database(_) => PortError::new(
            PortErrorKind::Unavailable,
            "channel.read_failed",
            "channel storage is temporarily unavailable",
            true,
        ),
        crate::ChannelError::Serialization(_) => PortError::new(
            PortErrorKind::InvariantViolation,
            "channel.serialization_failed",
            "channel projection could not be encoded",
            false,
        ),
    }
}

#[cfg(test)]
#[path = "ports_tests.rs"]
mod tests;
