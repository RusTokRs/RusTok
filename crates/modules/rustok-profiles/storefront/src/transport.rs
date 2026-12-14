#[cfg(target_arch = "wasm32")]
#[path = "transport/avatar_upload.rs"]
pub(crate) mod avatar_upload;
#[path = "transport/graphql_adapter.rs"]
mod graphql_adapter;
#[path = "transport/native_server_adapter.rs"]
mod native_server_adapter;

use rustok_ui_transport::{UiTransportPath, UiTransportResult, execute_selected_transport};

use crate::core::ProfilesStorefrontTransportProfile;
use crate::model::{
    ProfileAvatarChoice, ProfileAvatarReceipt, ProfileLocaleReceipt, ProfilesStorefrontFollowState,
    ProfilesStorefrontPage, SetProfilesStorefrontFollowCommand,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfilesStorefrontTransportContext {
    pub profile: ProfilesStorefrontTransportProfile,
    pub access_token: Option<String>,
    pub tenant_slug: Option<String>,
    pub current_user_id: Option<String>,
}

impl ProfilesStorefrontTransportContext {
    pub fn native() -> Self {
        Self {
            profile: ProfilesStorefrontTransportProfile::Native,
            access_token: None,
            tenant_slug: None,
            current_user_id: None,
        }
    }

    pub fn graphql_with_access_token(
        access_token: Option<String>,
        tenant_slug: Option<String>,
        current_user_id: Option<String>,
    ) -> Self {
        Self {
            profile: ProfilesStorefrontTransportProfile::Graphql,
            access_token,
            tenant_slug,
            current_user_id,
        }
    }

    fn path(&self) -> UiTransportPath {
        match self.profile {
            ProfilesStorefrontTransportProfile::Native => UiTransportPath::NativeServer,
            ProfilesStorefrontTransportProfile::Graphql => UiTransportPath::Graphql,
        }
    }
}

pub async fn load_profiles_storefront_page(
    context: ProfilesStorefrontTransportContext,
    handle: String,
    locale: Option<String>,
) -> UiTransportResult<ProfilesStorefrontPage> {
    let token = context.access_token.clone();
    let tenant = context.tenant_slug.clone();
    let current_user_id = context.current_user_id.clone();
    let native_user_id = current_user_id.clone();
    let native_tenant_slug = tenant.clone();
    let native_handle = handle.clone();
    let native_locale = locale.clone();
    execute_selected_transport(
        "profiles.storefront.page",
        context.path(),
        move || {
            native_server_adapter::load_profile(
                native_handle,
                native_locale,
                native_user_id,
                native_tenant_slug,
            )
        },
        move || graphql_adapter::load_profile(token, tenant, current_user_id, handle, locale),
    )
    .await
}

pub async fn set_profiles_storefront_follow(
    context: ProfilesStorefrontTransportContext,
    command: SetProfilesStorefrontFollowCommand,
) -> UiTransportResult<ProfilesStorefrontFollowState> {
    let token = context.access_token.clone();
    let tenant = context.tenant_slug.clone();
    let native_command = command.clone();
    let native_user_id = context.current_user_id.clone();
    let native_tenant_slug = context.tenant_slug.clone();
    execute_selected_transport(
        "profiles.storefront.follow.set",
        context.path(),
        move || native_server_adapter::set_follow(
            native_command,
            native_user_id,
            native_tenant_slug,
        ),
        move || graphql_adapter::set_follow(token, tenant, command),
    )
    .await
}

pub async fn set_profiles_storefront_locale(
    context: ProfilesStorefrontTransportContext,
    user_id: String,
    locale: Option<String>,
) -> UiTransportResult<ProfileLocaleReceipt> {
    let token = context.access_token.clone();
    let tenant = context.tenant_slug.clone();
    let native_locale = locale.clone();
    let native_user_id = user_id.clone();
    let expected_tenant_slug = context.tenant_slug.clone();
    execute_selected_transport(
        "profiles.storefront.locale.set",
        context.path(),
        move || native_server_adapter::set_locale(
            native_user_id,
            expected_tenant_slug,
            native_locale,
        ),
        move || graphql_adapter::set_locale(token, tenant, user_id, locale),
    )
    .await
}

pub async fn load_profile_avatar_choices(
    context: ProfilesStorefrontTransportContext,
    user_id: String,
) -> UiTransportResult<Vec<ProfileAvatarChoice>> {
    let path = context.path();
    let expected_tenant_slug = context.tenant_slug.clone();
    execute_selected_transport(
        "profiles.storefront.avatar.choices",
        path,
        move || native_server_adapter::avatar_choices(user_id, expected_tenant_slug),
        move || graphql_adapter::avatar_choices(context.access_token, context.tenant_slug),
    )
    .await
}

pub async fn set_profile_avatar(
    context: ProfilesStorefrontTransportContext,
    user_id: String,
    avatar_id: Option<String>,
) -> UiTransportResult<ProfileAvatarReceipt> {
    let path = context.path();
    let native_user_id = user_id.clone();
    let native_avatar_id = avatar_id.clone();
    let expected_tenant_slug = context.tenant_slug.clone();
    execute_selected_transport(
        "profiles.storefront.avatar.set",
        path,
        move || native_server_adapter::set_avatar(
            native_user_id,
            expected_tenant_slug,
            native_avatar_id,
        ),
        move || {
            graphql_adapter::set_avatar(
                context.access_token,
                context.tenant_slug,
                user_id,
                avatar_id,
            )
        },
    )
    .await
}

#[allow(dead_code)]
pub const PROFILES_STOREFRONT_TRANSPORT_FALLBACK_POLICY: &str = "never falls back";
