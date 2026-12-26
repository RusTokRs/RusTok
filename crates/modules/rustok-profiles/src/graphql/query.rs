use crate::ProfileTaxonomyRuntime;
use async_graphql::{Context, FieldError, Object, Result, dataloader::DataLoader};
use rustok_api::{
    AuthContext, PortError, StorageScope,
    graphql::{GraphQLError, require_module_enabled, resolve_graphql_locale},
};
use rustok_social_graph_ports::SocialGraphPrivacyRuntime;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    ProfileAccessAudience, ProfileError, ProfilePresentationService, ProfilePrivacyDecision,
    ProfilePrivacyService, ProfileService, ProfileSummaryLoader, ProfileSummaryLoaderKey,
};

use super::{MODULE_SLUG, types::*};

#[derive(Default)]
pub struct ProfilesQuery;

#[Object]
impl ProfilesQuery {
    async fn profile_by_handle(
        &self,
        ctx: &Context<'_>,
        handle: String,
        locale: Option<String>,
        #[graphql(name = "tenantId")] binding_hint: Option<Uuid>,
    ) -> Result<Option<GqlProfile>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let (scope, default_locale) = StorageScope::graphql(ctx, binding_hint)?;
        let audience = profile_access_audience(ctx);
        let locale = resolve_graphql_locale(ctx, locale.as_deref());

        let service = ProfilePresentationService::for_audience(db.clone(), audience)
            .with_social_graph_runtime(ctx.data_opt::<SocialGraphPrivacyRuntime>().cloned())
            .with_taxonomy_runtime(ctx.data_opt::<ProfileTaxonomyRuntime>().cloned());
        match service
            .get_profile_by_handle(scope, &handle, Some(locale.as_str()), Some(default_locale))
            .await
        {
            Ok(profile) => Ok(Some(GqlProfile::bound(profile, scope))),
            Err(ProfileError::ProfileByHandleNotFound(_)) => Ok(None),
            Err(err) => Err(map_profile_error(err)),
        }
    }

    async fn me_profile(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
    ) -> Result<Option<GqlProfile>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = require_human_user(ctx)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let (scope, default_locale) = StorageScope::graphql(ctx, None)?;
        let locale = resolve_graphql_locale(ctx, locale.as_deref());

        let service = ProfileService::new(db.clone())
            .with_taxonomy_runtime(ctx.data_opt::<ProfileTaxonomyRuntime>().cloned());
        match service
            .bind(scope)
            .get_profile(auth.user_id, Some(locale.as_str()), Some(default_locale))
            .await
        {
            Ok(profile) => Ok(Some(GqlProfile::bound(profile, scope))),
            Err(ProfileError::ProfileNotFound(_)) => Ok(None),
            Err(err) => Err(map_profile_error(err)),
        }
    }

    async fn profile_summary(
        &self,
        ctx: &Context<'_>,
        user_id: Uuid,
        locale: Option<String>,
        #[graphql(name = "tenantId")] binding_hint: Option<Uuid>,
    ) -> Result<Option<GqlProfileSummary>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let (scope, default_locale) = StorageScope::graphql(ctx, binding_hint)?;
        let audience = profile_access_audience(ctx);
        let locale = resolve_graphql_locale(ctx, locale.as_deref());

        let decision = ProfilePrivacyService::new(db.clone())
            .with_social_graph_runtime(ctx.data_opt::<SocialGraphPrivacyRuntime>().cloned())
            .evaluate_access(scope, user_id, audience)
            .await
            .map_err(map_profile_privacy_error)?;
        if !public_profile_decision_allows_result(decision) {
            return Ok(None);
        }

        if let Some(loader) = ctx.data_opt::<DataLoader<ProfileSummaryLoader>>() {
            let summary = loader
                .load_one(ProfileSummaryLoaderKey {
                    scope,
                    user_id,
                    requested_locale: Some(locale.clone()),
                    default_locale: Some(default_locale.to_owned()),
                })
                .await?;
            return Ok(summary.map(Into::into));
        }

        let service = ProfileService::new(db.clone())
            .with_taxonomy_runtime(ctx.data_opt::<ProfileTaxonomyRuntime>().cloned());
        match service
            .bind(scope)
            .get_profile_summary(user_id, Some(locale.as_str()), Some(default_locale))
            .await
        {
            Ok(summary) => Ok(Some(summary.into())),
            Err(ProfileError::ProfileNotFound(_)) => Ok(None),
            Err(err) => Err(map_profile_error(err)),
        }
    }
}

fn profile_access_audience(ctx: &Context<'_>) -> ProfileAccessAudience {
    let Some(auth) = ctx.data_opt::<AuthContext>() else {
        return ProfileAccessAudience::Anonymous;
    };

    if auth.is_service_principal() {
        ProfileAccessAudience::TrustedService { actor_id: None }
    } else {
        ProfileAccessAudience::Authenticated {
            actor_id: auth.user_id,
        }
    }
}

fn public_profile_decision_allows_result(decision: ProfilePrivacyDecision) -> bool {
    decision == ProfilePrivacyDecision::Allow
}

fn require_human_user(ctx: &Context<'_>) -> Result<AuthContext> {
    let auth = ctx
        .data::<AuthContext>()
        .cloned()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    if auth.is_service_principal() {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "meProfile requires human-user credentials",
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

fn map_profile_privacy_error(err: PortError) -> async_graphql::Error {
    <FieldError as GraphQLError>::internal_error(&err.message)
}

#[cfg(test)]
mod tests {
    use super::public_profile_decision_allows_result;
    use crate::ProfilePrivacyDecision;

    #[test]
    fn restricted_or_unavailable_profiles_are_hidden_from_public_queries() {
        assert!(public_profile_decision_allows_result(
            ProfilePrivacyDecision::Allow
        ));
        assert!(!public_profile_decision_allows_result(
            ProfilePrivacyDecision::Restricted
        ));
        assert!(!public_profile_decision_allows_result(
            ProfilePrivacyDecision::RecipientUnavailable
        ));
    }
}
