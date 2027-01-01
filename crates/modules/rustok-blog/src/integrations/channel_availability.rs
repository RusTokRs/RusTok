use std::{sync::Arc, time::Duration};

use rustok_api::{
    HostRuntimeContext, PLATFORM_FALLBACK_LOCALE, PortActor, PortError, PortErrorKind,
    RequestContext,
};
use rustok_channel_ports::{
    ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM, ChannelSelection,
    ChannelWriteReferencePort, normalize_channel_selection_slug, resolve_verified_active_selection,
};
use uuid::Uuid;

/// Module eligibility is independent of frontend identity and must come from
/// the selected platform/tenant authority, not a Channel or a raw override.
pub async fn blog_module_available_from_host(
    host: &HostRuntimeContext,
    storage: rustok_api::StorageScope,
) -> Result<bool, PortError> {
    let unavailable = || {
        PortError::unavailable(
            "blog.module_policy_unavailable",
            "Blog module availability is temporarily unavailable",
        )
    };
    let reader = host
        .shared_get::<rustok_api::module_policy::SharedModuleEffectivePolicyReader>()
        .ok_or_else(unavailable)?;
    reader
        .is_enabled(storage.for_adapter(), "blog")
        .await
        .map_err(|_| unavailable())
}

/// Blog's client for the Channel owner's public active frontend identity.
#[derive(Clone, Default)]
pub struct BlogChannelAvailability(Option<Arc<dyn ActiveChannelSelectionPort>>);

impl BlogChannelAvailability {
    pub(crate) fn new(port: Option<Arc<dyn ActiveChannelSelectionPort>>) -> Self {
        Self(port)
    }

    pub fn from_port(port: Arc<dyn ActiveChannelSelectionPort>) -> Self {
        Self::new(Some(port))
    }

    pub fn from_runtime(runtime: &HostRuntimeContext) -> Self {
        Self::new(
            runtime
                .shared_get::<Option<Arc<dyn ActiveChannelSelectionPort>>>()
                .unwrap_or_else(|| runtime.shared_get::<Arc<dyn ActiveChannelSelectionPort>>()),
        )
    }

    /// Check the host-resolved Channel identity, if this request carries one.
    pub async fn for_request(
        &self,
        storage: rustok_api::StorageScope,
        request: Option<&RequestContext>,
    ) -> Result<Option<bool>, PortError> {
        let Some(request) = request else {
            return Ok(None);
        };
        if !request.matches_binding(storage.for_adapter()) {
            return Err(PortError::forbidden(
                "blog.channel_tenant_mismatch",
                "Blog channel scope does not match the request",
            ));
        }
        let channel = match (request.channel_id, request.channel_slug.as_deref()) {
            (None, None) => return Ok(None),
            (Some(id), Some(slug)) => ChannelSelection::IdAndSlug {
                id,
                slug: slug.into(),
            },
            _ => return Ok(Some(false)),
        };
        match self.read(storage, channel, Some(request)).await {
            Err(error)
                if matches!(
                    error.kind,
                    PortErrorKind::NotFound | PortErrorKind::Validation
                ) =>
            {
                Ok(Some(false))
            }
            result => result.map(Some),
        }
    }

    pub(crate) async fn by_slug(
        &self,
        storage: rustok_api::StorageScope,
        slug: String,
    ) -> Result<bool, PortError> {
        let slug = normalize_channel_selection_slug(&slug)?;
        match self.read(storage, ChannelSelection::Slug(slug), None).await {
            Err(error) if error.kind == PortErrorKind::NotFound => Ok(false),
            result => result,
        }
    }

    pub(crate) async fn by_publication(
        &self,
        storage: rustok_api::StorageScope,
        scope: &rustok_api::ChannelPublicationScope,
    ) -> Result<bool, PortError> {
        if !storage.matches(scope.tenant_id) {
            return Ok(false);
        }
        match self
            .read(
                storage,
                ChannelSelection::IdAndSlug {
                    id: scope.channel_id,
                    slug: scope.slug.clone(),
                },
                None,
            )
            .await
        {
            Err(error) if error.kind == PortErrorKind::NotFound => Ok(false),
            result => result,
        }
    }

    async fn read(
        &self,
        storage: rustok_api::StorageScope,
        channel: ChannelSelection,
        request: Option<&RequestContext>,
    ) -> Result<bool, PortError> {
        let port = self.0.as_ref().ok_or_else(|| {
            PortError::unavailable(
                "blog.channel_provider_unavailable",
                "Blog channel availability is temporarily unavailable",
            )
        })?;
        let correlation_id = request
            .map(|request| request.correlation_id.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let context = storage
            .port_context(
                PortActor::service("blog"),
                request
                    .map(|request| request.locale.as_str())
                    .unwrap_or(PLATFORM_FALLBACK_LOCALE),
                correlation_id,
            )
            .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
            .with_deadline(Duration::from_secs(2));
        tokio::time::timeout(
            Duration::from_secs(2),
            resolve_verified_active_selection(
                port.as_ref(),
                context,
                storage.for_adapter(),
                channel,
            ),
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "blog.channel_timeout",
                "Blog channel verification timed out",
            )
        })?
        .map(|_| true)
    }
}

/// Selected Channel dependencies for the embedded Blog post owner. Public
/// reads remain portable; visibility writes retain the caller's transaction.
#[derive(Clone, Default)]
pub struct BlogChannelRuntime {
    availability: BlogChannelAvailability,
    write_reference:
        Option<Arc<dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>>,
}

impl BlogChannelRuntime {
    pub fn new(
        availability: BlogChannelAvailability,
        write_reference: Option<
            Arc<dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>,
        >,
    ) -> Self {
        Self {
            availability,
            write_reference,
        }
    }

    pub fn from_runtime(runtime: &HostRuntimeContext) -> Self {
        Self::new(
            BlogChannelAvailability::from_runtime(runtime),
            runtime.shared_get::<Arc<dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>>(),
        )
    }

    pub fn availability(&self) -> BlogChannelAvailability {
        self.availability.clone()
    }

    pub(crate) fn availability_ref(&self) -> &BlogChannelAvailability {
        &self.availability
    }

    pub(crate) fn write_reference(
        &self,
    ) -> Option<Arc<dyn ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>>>
    {
        self.write_reference.clone()
    }
}
