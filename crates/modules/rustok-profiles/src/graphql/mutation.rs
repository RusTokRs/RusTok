use crate::ProfileTaxonomyRuntime;
use std::{future::Future, sync::Arc, time::Duration};

use async_graphql::{Context, FieldError, Object, Result};
use rustok_api::{
    AuthContext, Patch, PortActor, PortError, PortErrorKind, StorageScope,
    graphql::{GraphQLError, require_module_enabled},
};
use rustok_core::{ModuleRuntimeExtensions, events::TransactionalEventBus};
use rustok_media_ports::MediaOwnReadyImageProvider;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    ProfileError, ProfileMediaSlot, ProfileMutationContext, ProfileMutationService,
    ProfileOperation, ProfileOperationTimer, ProfileRecord, ProfileResult,
    validate_profile_media_asset,
};

use super::{MODULE_SLUG, types::*};

#[derive(Default)]
pub struct ProfilesMutation;

#[Object]
impl ProfilesMutation {
    async fn upsert_my_profile(
        &self,
        ctx: &Context<'_>,
        input: GqlUpsertProfileInput,
    ) -> Result<GqlProfile> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_human_user(ctx)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let mutations = ProfileMutationService::new(db, event_bus)
            .with_taxonomy_runtime(ctx.data_opt::<ProfileTaxonomyRuntime>().cloned());
        let (scope, default_locale) = StorageScope::graphql(ctx, None)?;

        validate_profile_media_references(
            ctx,
            &auth,
            scope,
            default_locale,
            input.avatar_media_id,
            input.banner_media_id,
        )
        .await?;

        let profile = observe_profile_write(
            ProfileOperation::Upsert,
            scope,
            auth.user_id,
            mutations.upsert_profile_with_event(
                self_service_mutation_context(scope, default_locale, auth.user_id),
                input.into(),
            ),
        )
        .await?;

        Ok(GqlProfile::bound(profile, scope))
    }

    async fn update_my_profile_handle(
        &self,
        ctx: &Context<'_>,
        handle: String,
    ) -> Result<GqlProfile> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_human_user(ctx)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let mutations = ProfileMutationService::new(db, event_bus)
            .with_taxonomy_runtime(ctx.data_opt::<ProfileTaxonomyRuntime>().cloned());
        let (scope, default_locale) = StorageScope::graphql(ctx, None)?;

        let profile = observe_profile_write(
            ProfileOperation::UpdateHandle,
            scope,
            auth.user_id,
            mutations.update_profile_handle_with_event(
                self_service_mutation_context(scope, default_locale, auth.user_id),
                &handle,
            ),
        )
        .await?;

        Ok(GqlProfile::bound(profile, scope))
    }

    async fn update_my_profile_content(
        &self,
        ctx: &Context<'_>,
        input: GqlUpdateMyProfileContentInput,
    ) -> Result<GqlProfile> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_human_user(ctx)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let mutations = ProfileMutationService::new(db, event_bus)
            .with_taxonomy_runtime(ctx.data_opt::<ProfileTaxonomyRuntime>().cloned());
        let (scope, default_locale) = StorageScope::graphql(ctx, None)?;

        let profile = observe_profile_write(
            ProfileOperation::UpdateContent,
            scope,
            auth.user_id,
            mutations.update_profile_content_with_event(
                self_service_mutation_context(scope, default_locale, auth.user_id),
                &input.display_name,
                input.bio.as_deref(),
            ),
        )
        .await?;

        Ok(GqlProfile::bound(profile, scope))
    }

    async fn update_my_profile_locale(
        &self,
        ctx: &Context<'_>,
        preferred_locale: Option<String>,
    ) -> Result<GqlProfile> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_human_user(ctx)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let mutations = ProfileMutationService::new(db, event_bus)
            .with_taxonomy_runtime(ctx.data_opt::<ProfileTaxonomyRuntime>().cloned());
        let (scope, default_locale) = StorageScope::graphql(ctx, None)?;

        let profile = observe_profile_write(
            ProfileOperation::UpdateLocale,
            scope,
            auth.user_id,
            mutations.update_profile_locale_with_event(
                self_service_mutation_context(scope, default_locale, auth.user_id),
                preferred_locale.as_deref(),
            ),
        )
        .await?;

        Ok(GqlProfile::bound(profile, scope))
    }

    async fn update_my_profile_visibility(
        &self,
        ctx: &Context<'_>,
        visibility: GqlProfileVisibility,
    ) -> Result<GqlProfile> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_human_user(ctx)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let mutations = ProfileMutationService::new(db, event_bus)
            .with_taxonomy_runtime(ctx.data_opt::<ProfileTaxonomyRuntime>().cloned());
        let (scope, default_locale) = StorageScope::graphql(ctx, None)?;

        let profile = observe_profile_write(
            ProfileOperation::UpdateVisibility,
            scope,
            auth.user_id,
            mutations.update_profile_visibility_with_event(
                self_service_mutation_context(scope, default_locale, auth.user_id),
                visibility.into(),
            ),
        )
        .await?;

        Ok(GqlProfile::bound(profile, scope))
    }

    async fn update_my_profile_media(
        &self,
        ctx: &Context<'_>,
        input: GqlUpdateMyProfileMediaInput,
    ) -> Result<GqlProfile> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_human_user(ctx)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let mutations = ProfileMutationService::new(db, event_bus)
            .with_taxonomy_runtime(ctx.data_opt::<ProfileTaxonomyRuntime>().cloned());
        let (scope, default_locale) = StorageScope::graphql(ctx, None)?;

        let (avatar_media_id, banner_media_id) = input.into_patches();
        let asset_to_validate = |patch: &Patch<Uuid>| match patch {
            Patch::Set(id) => Some(*id),
            Patch::Clear | Patch::Keep => None,
        };
        validate_profile_media_references(
            ctx,
            &auth,
            scope,
            default_locale,
            asset_to_validate(&avatar_media_id),
            asset_to_validate(&banner_media_id),
        )
        .await?;

        let profile = observe_profile_write(
            ProfileOperation::UpdateMedia,
            scope,
            auth.user_id,
            mutations.update_profile_media_with_event(
                self_service_mutation_context(scope, default_locale, auth.user_id),
                avatar_media_id,
                banner_media_id,
            ),
        )
        .await?;

        Ok(GqlProfile::bound(profile, scope))
    }
}

fn self_service_mutation_context<'a>(
    scope: StorageScope,
    default_locale: &'a str,
    user_id: Uuid,
) -> ProfileMutationContext<'a> {
    ProfileMutationContext {
        scope,
        actor_id: user_id,
        user_id,
        default_locale: Some(default_locale),
    }
}

async fn observe_profile_write<F>(
    operation: ProfileOperation,
    scope: StorageScope,
    user_id: Uuid,
    future: F,
) -> Result<ProfileRecord>
where
    F: Future<Output = ProfileResult<ProfileRecord>>,
{
    let timer = ProfileOperationTimer::start(operation, scope, user_id);
    let result = future.await;
    timer.finish_profile_result(&result);
    result.map_err(map_profile_error)
}

async fn validate_profile_media_references(
    ctx: &Context<'_>,
    auth: &AuthContext,
    scope: StorageScope,
    default_locale: &str,
    avatar_media_id: Option<Uuid>,
    banner_media_id: Option<Uuid>,
) -> Result<()> {
    if avatar_media_id.is_none() && banner_media_id.is_none() {
        return Ok(());
    }

    require_module_enabled(ctx, "media").await?;
    let provider = ctx
        .data_opt::<Arc<ModuleRuntimeExtensions>>()
        .and_then(|extensions| extensions.get::<MediaOwnReadyImageProvider>())
        .ok_or_else(|| {
            <FieldError as GraphQLError>::internal_error("Profile media could not be verified")
        })?;
    let context = scope
        .port_context(
            PortActor::user(auth.user_id.to_string()),
            default_locale,
            format!("profile-media-validation-{}", Uuid::new_v4()),
        )
        .with_deadline(Duration::from_secs(2));

    for (slot, media_id) in [
        (ProfileMediaSlot::Avatar, avatar_media_id),
        (ProfileMediaSlot::Banner, banner_media_id),
    ] {
        let Some(media_id) = media_id else {
            continue;
        };
        let asset = provider
            .0
            .get_own_ready_image(context.clone(), media_id)
            .await
            .map_err(|error| map_profile_media_read_error(slot, error))?;
        if asset.id != media_id {
            return Err(<FieldError as GraphQLError>::internal_error(
                "Profile media could not be verified",
            ));
        }
        validate_profile_media_asset(scope, auth.user_id, slot, &asset)
            .map_err(map_profile_error)?;
    }

    Ok(())
}

fn map_profile_media_read_error(slot: ProfileMediaSlot, error: PortError) -> async_graphql::Error {
    match error.kind {
        PortErrorKind::NotFound | PortErrorKind::Validation => {
            <FieldError as GraphQLError>::bad_user_input(&format!(
                "profile {} media asset is not an eligible image",
                slot.as_str()
            ))
        }
        _ => <FieldError as GraphQLError>::internal_error("Profile media could not be verified"),
    }
}

fn require_human_user(ctx: &Context<'_>) -> Result<AuthContext> {
    let auth = ctx
        .data::<AuthContext>()
        .cloned()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    if auth.is_service_principal() {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Profile self-service mutations require human-user credentials",
        ));
    }
    Ok(auth)
}

fn map_profile_error(error: ProfileError) -> async_graphql::Error {
    let message = error.to_string();
    match error {
        ProfileError::EmptyDisplayName
        | ProfileError::DisplayNameTooLong
        | ProfileError::EmptyHandle
        | ProfileError::InvalidHandle
        | ProfileError::HandleTooShort
        | ProfileError::HandleTooLong
        | ProfileError::ReservedHandle(_)
        | ProfileError::InvalidLocale(_)
        | ProfileError::Validation(_)
        | ProfileError::DuplicateHandle(_) => {
            <FieldError as GraphQLError>::bad_user_input(&message)
        }
        ProfileError::ProfileNotFound(_) | ProfileError::ProfileByHandleNotFound(_) => {
            <FieldError as GraphQLError>::not_found(&message)
        }
        ProfileError::LocalizedCopyNotFound(_)
        | ProfileError::PresentationUnavailable
        | ProfileError::EventPublishUnavailable
        | ProfileError::TaxonomyUnavailable(_)
        | ProfileError::Database(_) => <FieldError as GraphQLError>::internal_error(&message),
    }
}
