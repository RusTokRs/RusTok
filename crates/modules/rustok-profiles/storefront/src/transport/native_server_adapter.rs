use leptos::prelude::*;
use std::fmt::{Display, Formatter};

use crate::model::{
    ProfileAvatarChoice, ProfileAvatarReceipt, ProfileLocaleReceipt, ProfilesStorefrontFollowState,
    ProfilesStorefrontPage, SetProfilesStorefrontFollowCommand,
};
#[cfg(feature = "ssr")]
use crate::model::{ProfilesStorefrontImage, ProfilesStorefrontProfile};

#[derive(Debug, Clone)]
pub struct NativeProfilesStorefrontError(pub String);

impl Display for NativeProfilesStorefrontError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0.as_str())
    }
}

impl std::error::Error for NativeProfilesStorefrontError {}

impl From<ServerFnError> for NativeProfilesStorefrontError {
    fn from(value: ServerFnError) -> Self {
        Self(value.to_string())
    }
}

pub async fn load_profile(
    handle: String,
    locale: Option<String>,
    expected_user_id: Option<String>,
    expected_tenant_slug: Option<String>,
) -> Result<ProfilesStorefrontPage, NativeProfilesStorefrontError> {
    match expected_user_id {
        Some(user_id) => {
            let tenant_slug = expected_tenant_slug.ok_or_else(|| {
                NativeProfilesStorefrontError("verified profile tenant is unavailable".into())
            })?;
            profiles_storefront_authenticated_profile_native(handle, locale, user_id, tenant_slug)
                .await
        }
        None => profiles_storefront_profile_native(handle, locale).await,
    }
    .map_err(Into::into)
}

pub async fn set_follow(
    command: SetProfilesStorefrontFollowCommand,
    expected_user_id: Option<String>,
    expected_tenant_slug: Option<String>,
) -> Result<ProfilesStorefrontFollowState, NativeProfilesStorefrontError> {
    let expected_user_id = expected_user_id.ok_or_else(|| {
        NativeProfilesStorefrontError("verified profile owner is unavailable".into())
    })?;
    let expected_tenant_slug = expected_tenant_slug.ok_or_else(|| {
        NativeProfilesStorefrontError("verified profile tenant is unavailable".into())
    })?;
    profiles_storefront_follow_native(command, expected_user_id, expected_tenant_slug)
        .await
        .map_err(Into::into)
}

pub async fn avatar_choices(
    user_id: String,
    expected_tenant_slug: Option<String>,
) -> Result<Vec<ProfileAvatarChoice>, NativeProfilesStorefrontError> {
    let expected_tenant_slug = expected_tenant_slug.ok_or_else(|| {
        NativeProfilesStorefrontError("verified profile tenant is unavailable".into())
    })?;
    profiles_avatar_choices_native(user_id, expected_tenant_slug)
        .await
        .map_err(Into::into)
}

pub async fn set_avatar(
    user_id: String,
    expected_tenant_slug: Option<String>,
    avatar_id: Option<String>,
) -> Result<ProfileAvatarReceipt, NativeProfilesStorefrontError> {
    let expected_tenant_slug = expected_tenant_slug.ok_or_else(|| {
        NativeProfilesStorefrontError("verified profile tenant is unavailable".into())
    })?;
    profiles_avatar_set_native(user_id, expected_tenant_slug, avatar_id)
        .await
        .map_err(Into::into)
}

#[cfg(feature = "ssr")]
async fn avatar_owner(
    expected_user_id: &str,
    expected_tenant_slug: &str,
    require_media: bool,
) -> Result<
    (
        rustok_api::HostRuntimeContext,
        rustok_api::AuthContext,
        rustok_api::TenantContext,
    ),
    ServerFnError,
> {
    use rustok_api::{AuthContext, HostRuntimeContext, TenantContext};
    let runtime = expect_context::<HostRuntimeContext>();
    let auth = leptos_axum::extract::<AuthContext>()
        .await
        .map_err(ServerFnError::new)?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(ServerFnError::new)?;
    if auth.is_service_principal()
        || auth.tenant_id != tenant.id
        || !profile_owner_scope_matches(
            expected_user_id,
            expected_tenant_slug,
            auth.user_id.to_string().as_str(),
            tenant.slug.as_str(),
        )
    {
        return Err(ServerFnError::new("profile owner changed"));
    }
    for module in ["profiles", "media"]
        .into_iter()
        .filter(|module| require_media || *module == "profiles")
    {
        if !rustok_api::is_tenant_module_enabled(runtime.db(), tenant.id, module)
            .await
            .map_err(|_| ServerFnError::new("avatar module availability could not be verified"))?
        {
            return Err(ServerFnError::new("avatar selection is unavailable"));
        }
    }
    Ok((runtime, auth, tenant))
}

#[server(
    prefix = "/api/fn",
    endpoint = "profiles/storefront/avatar-choices",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn profiles_avatar_choices_native(
    expected_user_id: String,
    expected_tenant_slug: String,
) -> Result<Vec<ProfileAvatarChoice>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (runtime, auth, tenant) =
            avatar_owner(&expected_user_id, &expected_tenant_slug, true).await?;
        let provider = runtime
            .shared_get::<rustok_media_ports::MediaOwnReadyImageProvider>()
            .ok_or_else(|| ServerFnError::new("image selection is unavailable"))?;
        let choices = provider
            .0
            .list_own_ready_images(own_ready_profile_image_context(&tenant, &auth))
            .await
            .map_err(|_| ServerFnError::new("image selection is unavailable"))?;
        Ok(choices
            .into_iter()
            .map(|choice| ProfileAvatarChoice {
                id: choice.id.to_string(),
                original_name: choice.original_name,
            })
            .collect())
    }

    #[cfg(not(feature = "ssr"))]
    {
        let _ = (expected_user_id, expected_tenant_slug);
        Err(ServerFnError::new(
            "profiles storefront native transport requires the `ssr` feature",
        ))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "profiles/storefront/avatar",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn profiles_avatar_set_native(
    expected_user_id: String,
    expected_tenant_slug: String,
    avatar_id: Option<String>,
) -> Result<ProfileAvatarReceipt, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::Patch;
        use rustok_core::events::TransactionalEventBus;
        use rustok_profiles::{
            ProfileMediaSlot, ProfileMutationContext, ProfileMutationService,
            validate_profile_media_asset,
        };
        let (runtime, auth, tenant) = avatar_owner(
            &expected_user_id,
            &expected_tenant_slug,
            avatar_id.is_some(),
        )
        .await?;
        let avatar = if let Some(id) = avatar_id {
            let id =
                uuid::Uuid::parse_str(&id).map_err(|_| ServerFnError::new("invalid avatar ID"))?;
            let provider = runtime
                .shared_get::<rustok_media_ports::MediaOwnReadyImageProvider>()
                .ok_or_else(|| ServerFnError::new("image selection is unavailable"))?;
            let asset = provider
                .0
                .get_own_ready_image(own_ready_profile_image_context(&tenant, &auth), id)
                .await
                .map_err(|_| ServerFnError::new("avatar is not an eligible image"))?;
            if asset.id != id {
                return Err(ServerFnError::new("avatar is not an eligible image"));
            }
            validate_profile_media_asset(tenant.id, auth.user_id, ProfileMediaSlot::Avatar, &asset)
                .map_err(|_| ServerFnError::new("avatar is not an eligible image"))?;
            Patch::Set(id)
        } else {
            Patch::Clear
        };
        let event_bus = runtime
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| ServerFnError::new("Profiles transactional event bus is unavailable"))?;
        let profile = ProfileMutationService::new(runtime.db(), &event_bus)
            .with_taxonomy_runtime(runtime.shared_get::<rustok_profiles::ProfileTaxonomyRuntime>())
            .update_profile_media_with_event(
                ProfileMutationContext {
                    tenant_id: tenant.id,
                    actor_id: auth.user_id,
                    user_id: auth.user_id,
                    tenant_default_locale: Some(tenant.default_locale.as_str()),
                },
                avatar,
                Patch::Keep,
            )
            .await
            .map_err(|_| ServerFnError::new("profile avatar could not be confirmed"))?;
        Ok(ProfileAvatarReceipt {
            user_id: profile.user_id.to_string(),
            avatar_media_id: profile.avatar_media_id.map(|id| id.to_string()),
        })
    }

    #[cfg(not(feature = "ssr"))]
    {
        let _ = (expected_user_id, expected_tenant_slug, avatar_id);
        Err(ServerFnError::new(
            "profiles storefront native transport requires the `ssr` feature",
        ))
    }
}

pub async fn set_locale(
    expected_user_id: String,
    expected_tenant_slug: Option<String>,
    locale: Option<String>,
) -> Result<ProfileLocaleReceipt, NativeProfilesStorefrontError> {
    let expected_tenant_slug = expected_tenant_slug.ok_or_else(|| {
        NativeProfilesStorefrontError("verified profile tenant is unavailable".into())
    })?;
    profiles_storefront_locale_native(expected_user_id, expected_tenant_slug, locale)
        .await
        .map_err(Into::into)
}

#[server(
    prefix = "/api/fn",
    endpoint = "profiles/storefront/locale",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn profiles_storefront_locale_native(
    expected_user_id: String,
    expected_tenant_slug: String,
    locale: Option<String>,
) -> Result<ProfileLocaleReceipt, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{AuthContext, HostRuntimeContext, TenantContext};
        use rustok_core::events::TransactionalEventBus;
        use rustok_profiles::{ProfileMutationContext, ProfileMutationService};

        let runtime = expect_context::<HostRuntimeContext>();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        if auth.is_service_principal()
            || auth.tenant_id != tenant.id
            || !profile_owner_scope_matches(
                &expected_user_id,
                &expected_tenant_slug,
                auth.user_id.to_string().as_str(),
                tenant.slug.as_str(),
            )
        {
            return Err(ServerFnError::new("profile owner changed"));
        }
        let enabled = rustok_api::is_tenant_module_enabled(runtime.db(), tenant.id, "profiles")
            .await
            .map_err(|_| {
                ServerFnError::new("profiles module availability could not be verified")
            })?;
        if !enabled {
            return Err(ServerFnError::new("profiles module is disabled"));
        }
        let event_bus = runtime
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| ServerFnError::new("Profiles transactional event bus is unavailable"))?;
        let profile = ProfileMutationService::new(runtime.db(), &event_bus)
            .with_taxonomy_runtime(runtime.shared_get::<rustok_profiles::ProfileTaxonomyRuntime>())
            .update_profile_locale_with_event(
                ProfileMutationContext {
                    tenant_id: tenant.id,
                    actor_id: auth.user_id,
                    user_id: auth.user_id,
                    tenant_default_locale: Some(tenant.default_locale.as_str()),
                },
                locale.as_deref(),
            )
            .await
            .map_err(|_| ServerFnError::new("profile language could not be confirmed"))?;

        Ok(ProfileLocaleReceipt {
            user_id: profile.user_id.to_string(),
            preferred_locale: profile.preferred_locale,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (expected_user_id, expected_tenant_slug, locale);
        Err(ServerFnError::new(
            "profiles storefront native transport requires the `ssr` feature",
        ))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "profiles/storefront/authenticated-profile",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn profiles_storefront_authenticated_profile_native(
    handle: String,
    locale: Option<String>,
    expected_user_id: String,
    expected_tenant_slug: String,
) -> Result<ProfilesStorefrontPage, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let auth = leptos_axum::extract::<rustok_api::AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        if auth.is_service_principal()
            || auth.tenant_id != tenant.id
            || !profile_owner_scope_matches(
                &expected_user_id,
                &expected_tenant_slug,
                auth.user_id.to_string().as_str(),
                tenant.slug.as_str(),
            )
        {
            return Err(ServerFnError::new("profile owner changed"));
        }
        profiles_storefront_profile_native(handle, locale).await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (handle, locale, expected_user_id, expected_tenant_slug);
        Err(ServerFnError::new(
            "profiles storefront native transport requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "profiles/storefront/profile")]
async fn profiles_storefront_profile_native(
    handle: String,
    locale: Option<String>,
) -> Result<ProfilesStorefrontPage, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::{
            HostRuntimeContext, OptionalAuthContext, PortActor, PortContext, TenantContext,
            request::RequestContext,
        };
        use rustok_media_ports::MediaPublicImageProvider;
        use rustok_profiles::{
            ProfileAccessAudience, ProfileError, ProfileMediaSlot, ProfilePresentationService,
        };
        use rustok_social_graph::{
            SocialGraphFollowReadPort, SocialGraphPairRequest, SocialGraphService,
        };
        use rustok_social_graph_ports::SocialGraphPrivacyRuntime;
        use std::time::Duration;
        use uuid::Uuid;

        let runtime = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0;
        if auth
            .as_ref()
            .is_some_and(|auth| auth.tenant_id != tenant.id)
        {
            return Err(ServerFnError::new("profiles tenant mismatch"));
        }
        let human_auth = auth.filter(|auth| !auth.is_service_principal());
        let viewer_authenticated = human_auth.is_some();
        let audience = human_auth
            .as_ref()
            .map(|auth| ProfileAccessAudience::Authenticated {
                actor_id: auth.user_id,
            })
            .unwrap_or(ProfileAccessAudience::Anonymous);
        let effective_locale = locale
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(request.locale.as_str())
            .to_string();
        let db = runtime.db_clone();
        let profile = match ProfilePresentationService::for_audience(db.clone(), audience)
            .with_social_graph_runtime(runtime.shared_get::<SocialGraphPrivacyRuntime>())
            .with_taxonomy_runtime(runtime.shared_get::<rustok_profiles::ProfileTaxonomyRuntime>())
            .get_profile_by_handle(
                tenant.id,
                handle.trim(),
                Some(effective_locale.as_str()),
                Some(tenant.default_locale.as_str()),
            )
            .await
        {
            Ok(profile) => profile,
            Err(ProfileError::ProfileByHandleNotFound(_)) => {
                return Ok(ProfilesStorefrontPage {
                    profile: None,
                    viewer_authenticated,
                    is_self: false,
                    follow_state: None,
                });
            }
            Err(error) => return Err(ServerFnError::new(error.to_string())),
        };

        let media_public_images = runtime
            .shared_get::<MediaPublicImageProvider>()
            .map(|provider| provider.port());
        let (avatar_image, banner_image) = if let Some(media) = media_public_images {
            let alt = Some(profile.display_name.clone());
            (
                load_public_profile_image(
                    media.as_ref(),
                    tenant.id,
                    profile.user_id,
                    profile.avatar_media_id,
                    alt.clone(),
                    ProfileMediaSlot::Avatar,
                    effective_locale.as_str(),
                    request.channel_slug.as_deref(),
                )
                .await,
                load_public_profile_image(
                    media.as_ref(),
                    tenant.id,
                    profile.user_id,
                    profile.banner_media_id,
                    alt,
                    ProfileMediaSlot::Banner,
                    effective_locale.as_str(),
                    request.channel_slug.as_deref(),
                )
                .await,
            )
        } else {
            (None, None)
        };

        let is_self = human_auth
            .as_ref()
            .is_some_and(|auth| auth.user_id == profile.user_id);
        let follow_state = if let Some(auth) = human_auth.as_ref().filter(|_| !is_self) {
            let mut context = PortContext::new(
                tenant.id.to_string(),
                PortActor::user(auth.user_id.to_string()),
                effective_locale.clone(),
                format!("profiles-storefront-native-read-{}", Uuid::new_v4()),
            )
            .with_deadline(Duration::from_secs(5));
            for permission in &auth.permissions {
                context = context.with_claim(permission.to_string());
            }
            if let Some(channel) = request.channel_slug.as_deref() {
                context = context.with_channel(channel.to_string());
            }
            SocialGraphFollowReadPort::source_follow_state(
                &SocialGraphService::new(db),
                context,
                SocialGraphPairRequest {
                    source_user_id: auth.user_id,
                    target_user_id: profile.user_id,
                },
            )
            .await
            .ok()
            .map(|state| ProfilesStorefrontFollowState {
                user_id: state.target_user_id.to_string(),
                following: state.following,
                revision: state.revision.map(|revision| revision.to_string()),
            })
        } else {
            None
        };

        Ok(ProfilesStorefrontPage {
            profile: Some(map_profile(profile, avatar_image, banner_image)),
            viewer_authenticated,
            is_self,
            follow_state,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (handle, locale);
        Err(ServerFnError::new(
            "profiles storefront native transport requires the `ssr` feature",
        ))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "profiles/storefront/follow",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn profiles_storefront_follow_native(
    command: SetProfilesStorefrontFollowCommand,
    expected_user_id: String,
    expected_tenant_slug: String,
) -> Result<ProfilesStorefrontFollowState, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::{
            AuthContext, HostRuntimeContext, PortActor, PortContext, TenantContext,
            request::RequestContext,
        };
        use rustok_core::events::TransactionalEventBus;
        use rustok_social_graph::{
            SetSocialRelationCommand, SocialGraphCommandPort, SocialGraphService,
            SocialRelationKind,
        };
        use std::time::Duration;
        use uuid::Uuid;

        let runtime = expect_context::<HostRuntimeContext>();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        if auth.is_service_principal() {
            return Err(ServerFnError::new(
                "follow operations require human-user credentials",
            ));
        }
        if auth.tenant_id != tenant.id
            || !profile_owner_scope_matches(
                &expected_user_id,
                &expected_tenant_slug,
                auth.user_id.to_string().as_str(),
                tenant.slug.as_str(),
            )
        {
            return Err(ServerFnError::new("profile owner changed"));
        }
        let target_user_id = Uuid::parse_str(command.user_id.trim())
            .map_err(|_| ServerFnError::new("user_id must be a UUID"))?;
        if target_user_id == auth.user_id {
            return Err(ServerFnError::new("cannot follow your own profile"));
        }
        let expected_revision = command
            .expected_revision
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| {
                value
                    .parse::<i64>()
                    .ok()
                    .filter(|revision| *revision > 0)
                    .ok_or_else(|| ServerFnError::new("expected revision must be positive"))
            })
            .transpose()?;
        let idempotency_key = command.idempotency_key.trim();
        if idempotency_key.is_empty() {
            return Err(ServerFnError::new("idempotency key must not be empty"));
        }
        let mut context = PortContext::new(
            tenant.id.to_string(),
            PortActor::user(auth.user_id.to_string()),
            request.locale,
            format!("profiles-storefront-native-write-{}", Uuid::new_v4()),
        )
        .with_deadline(Duration::from_secs(5))
        .with_idempotency_key(idempotency_key.to_string());
        for permission in &auth.permissions {
            context = context.with_claim(permission.to_string());
        }
        if let Some(channel) = request.channel_slug.as_deref() {
            context = context.with_channel(channel.to_string());
        }
        let event_bus = runtime
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                ServerFnError::new("Social Graph transactional event bus is unavailable")
            })?;
        let relation = SocialGraphCommandPort::set_relation(
            &SocialGraphService::with_event_bus(runtime.db_clone(), event_bus),
            context,
            SetSocialRelationCommand {
                source_user_id: auth.user_id,
                target_user_id,
                relation_kind: SocialRelationKind::Follow,
                active: command.following,
                expected_revision,
            },
        )
        .await
        .map_err(|error| ServerFnError::new(error.message))?;

        if relation.tenant_id != tenant.id
            || relation.source_user_id != auth.user_id
            || relation.target_user_id != target_user_id
            || relation.relation_kind != SocialRelationKind::Follow
            || relation.active != command.following
            || relation.revision <= 0
        {
            return Err(ServerFnError::new(
                "follow mutation receipt did not match the command",
            ));
        }

        Ok(ProfilesStorefrontFollowState {
            user_id: relation.target_user_id.to_string(),
            following: relation.active,
            revision: Some(relation.revision.to_string()),
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (command, expected_user_id, expected_tenant_slug);
        Err(ServerFnError::new(
            "profiles storefront native transport requires the `ssr` feature",
        ))
    }
}

fn profile_owner_scope_matches(
    expected_user_id: &str,
    expected_tenant_slug: &str,
    actual_user_id: &str,
    actual_tenant_slug: &str,
) -> bool {
    !expected_user_id.is_empty()
        && !expected_tenant_slug.is_empty()
        && expected_user_id == actual_user_id
        && expected_tenant_slug == actual_tenant_slug
}

#[cfg(test)]
mod owner_scope_tests {
    use super::profile_owner_scope_matches;

    const USER_A: &str = "550e8400-e29b-41d4-a716-446655440000";
    const USER_B: &str = "550e8400-e29b-41d4-a716-446655440001";

    #[test]
    fn native_profile_commands_require_the_original_user_and_tenant() {
        assert!(profile_owner_scope_matches(
            USER_A, "store-a", USER_A, "store-a"
        ));
        assert!(!profile_owner_scope_matches(
            USER_A, "store-a", USER_B, "store-a"
        ));
        assert!(!profile_owner_scope_matches(
            USER_A, "store-a", USER_A, "store-b"
        ));
        assert!(!profile_owner_scope_matches(
            "", "store-a", USER_A, "store-a"
        ));
        assert!(!profile_owner_scope_matches(USER_A, "", USER_A, "store-a"));
    }
}

#[cfg(feature = "ssr")]
fn own_ready_profile_image_context(
    tenant: &rustok_api::TenantContext,
    auth: &rustok_api::AuthContext,
) -> rustok_api::PortContext {
    use rustok_api::{PortActor, PortContext};

    PortContext::new(
        tenant.id.to_string(),
        PortActor::user(auth.user_id.to_string()),
        tenant.default_locale.as_str(),
        format!("profile-avatar-{}", uuid::Uuid::new_v4()),
    )
    .with_deadline(std::time::Duration::from_secs(2))
}

#[cfg(feature = "ssr")]
async fn load_public_profile_image(
    media: &dyn rustok_media_ports::MediaPublicImageReadPort,
    tenant_id: uuid::Uuid,
    profile_user_id: uuid::Uuid,
    media_id: Option<uuid::Uuid>,
    alt: Option<String>,
    slot: rustok_profiles::ProfileMediaSlot,
    locale: &str,
    channel: Option<&str>,
) -> Option<ProfilesStorefrontImage> {
    use rustok_api::{PortActor, PortContext};
    use std::time::Duration;

    let media_id = media_id?;
    let mut context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("profiles-storefront-presentation"),
        locale,
        format!(
            "profiles-storefront-native-{}-image-{}",
            slot.as_str(),
            uuid::Uuid::new_v4()
        ),
    )
    .with_deadline(Duration::from_secs(2));
    if let Some(channel) = channel {
        context = context.with_channel(channel.to_string());
    }

    match media.get_public_image_asset(context, media_id, alt).await {
        Ok(public_asset) => {
            if let Err(error) = rustok_profiles::validate_profile_media_asset(
                tenant_id,
                profile_user_id,
                slot,
                &public_asset.asset,
            ) {
                tracing::warn!(
                    tenant_id = %tenant_id,
                    profile_user_id = %profile_user_id,
                    profile_media_slot = slot.as_str(),
                    media_id = %media_id,
                    error = %error,
                    "Storefront profile image reference failed owner validation"
                );
                return None;
            }
            public_asset
                .descriptor
                .and_then(rustok_profiles::profile_image_presentation)
                .map(map_profile_image)
        }
        Err(error) => {
            tracing::warn!(
                tenant_id = %tenant_id,
                profile_user_id = %profile_user_id,
                profile_media_slot = slot.as_str(),
                media_id = %media_id,
                error_code = %error.code,
                "Storefront profile image presentation is unavailable"
            );
            None
        }
    }
}

#[cfg(feature = "ssr")]
fn map_profile_image(value: rustok_profiles::ProfileImagePresentation) -> ProfilesStorefrontImage {
    ProfilesStorefrontImage {
        url: value.url,
        alt: value.alt,
        width: value.width,
        height: value.height,
        mime_type: value.mime_type,
    }
}

#[cfg(feature = "ssr")]
fn map_profile(
    value: rustok_profiles::ProfileRecord,
    avatar_image: Option<ProfilesStorefrontImage>,
    banner_image: Option<ProfilesStorefrontImage>,
) -> ProfilesStorefrontProfile {
    ProfilesStorefrontProfile {
        user_id: value.user_id.to_string(),
        handle: value.handle,
        display_name: value.display_name,
        bio: value.bio,
        tags: value.tags,
        avatar_media_id: value.avatar_media_id.map(|id| id.to_string()),
        banner_media_id: value.banner_media_id.map(|id| id.to_string()),
        avatar_image,
        banner_image,
        preferred_locale: value.preferred_locale,
        visibility: value.visibility.as_str().to_string(),
    }
}
