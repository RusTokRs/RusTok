use rustok_api::context::{oauth_scope_list_is_bounded, scope_matches};
use sea_orm::TransactionTrait;
use uuid::Uuid;

use crate::error::{Error, Result};

use super::oauth_app::{
    GrantConsentAttempt, OAuthAppService, lock_oauth_app_for_mutation, lock_oauth_user_for_mutation,
};

impl OAuthAppService {
    /// Grant consent only after validating every authority dimension at the
    /// service boundary. Callers cannot persist scopes for another tenant,
    /// inactive user, inactive client, or scopes outside the app policy.
    pub async fn grant_consent_strict(
        db: &sea_orm::DatabaseConnection,
        app_id: Uuid,
        user_id: Uuid,
        tenant_id: Uuid,
        scopes: Vec<String>,
    ) -> Result<()> {
        if scopes.is_empty() || !oauth_scope_list_is_bounded(&scopes) {
            return Err(Error::BadRequest(
                "OAuth consent scopes are empty, invalid or excessive".to_string(),
            ));
        }

        // Reserve the active tenant before the app and subject, matching token
        // issuance. The fence remains held until the consent transaction ends.
        rustok_auth::application_clock::admit_now(db).await?;
        let tx = db.begin().await?;
        if !rustok_auth::lock_active_auth_tenant(&tx, tenant_id).await? {
            return Err(Error::Unauthorized(
                "OAuth tenant is inactive or unavailable".to_string(),
            ));
        }
        let app = lock_oauth_app_for_mutation(&tx, app_id, tenant_id)
            .await?
            .filter(|app| app.is_active())
            .ok_or(Error::NotFound)?;
        let user = lock_oauth_user_for_mutation(&tx, user_id, tenant_id)
            .await?
            .filter(|user| user.is_active())
            .ok_or_else(|| {
                Error::Unauthorized("OAuth consent subject is missing or inactive".to_string())
            })?;

        Self::grant_locked_user_consent(&tx, &app, &user, scopes).await?;
        crate::services::auth_lifecycle::commit_auth_transaction(tx, "grant_consent_strict")
            .await?;
        Ok(())
    }

    pub(crate) async fn grant_locked_user_consent(
        tx: &sea_orm::DatabaseTransaction,
        app: &crate::models::oauth_apps::Model,
        user: &crate::models::users::Model,
        scopes: Vec<String>,
    ) -> Result<()> {
        if !app.is_active() || !user.is_active() || user.tenant_id != app.tenant_id {
            return Err(Error::Unauthorized(
                "OAuth consent authority is inactive or mismatched".to_string(),
            ));
        }
        if scopes.is_empty() || !oauth_scope_list_is_bounded(&scopes) {
            return Err(Error::BadRequest(
                "OAuth consent scopes are empty, invalid or excessive".to_string(),
            ));
        }
        let allowed_scopes = app
            .decoded_scopes()
            .map_err(|_| Error::InternalServerError)?;
        if !oauth_scope_list_is_bounded(&allowed_scopes) {
            return Err(Error::BadRequest(
                "OAuth application scope policy is invalid".into(),
            ));
        }
        let mut normalized = Vec::with_capacity(scopes.len());
        for scope in scopes {
            if !scope_matches(&allowed_scopes, &scope) {
                return Err(Error::BadRequest(format!(
                    "OAuth consent scope `{scope}` is not allowed by the application"
                )));
            }
            if !normalized.contains(&scope) {
                normalized.push(scope);
            }
        }

        let scopes_json =
            serde_json::to_value(&normalized).map_err(|_| Error::InternalServerError)?;
        let now = rustok_auth::application_clock::verified_now(tx).await?;
        OAuthAppService::grant_consent_in_transaction(
            tx,
            app.id,
            user.id,
            app.tenant_id,
            &scopes_json,
            now,
        )
        .await
        .map_err(|attempt| match attempt {
            GrantConsentAttempt::UniqueRace => Error::Conflict(
                "OAuth consent changed concurrently; retry the operation".to_string(),
            ),
            GrantConsentAttempt::Fatal(error) => error,
        })?;
        // Grant writes must not silently alter the locked client or subject.
        use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
        let stored_app = crate::models::oauth_apps::Entity::find_by_id(app.id)
            .filter(crate::models::oauth_apps::Column::TenantId.eq(app.tenant_id))
            .one(tx)
            .await?;
        let stored_user = crate::models::users::Entity::find_by_id(user.id)
            .filter(crate::models::users::Column::TenantId.eq(app.tenant_id))
            .one(tx)
            .await?;
        if stored_app.as_ref() != Some(app) || stored_user.as_ref() != Some(user) {
            return Err(Error::InternalServerError);
        }
        rustok_auth::application_clock::verified_now(tx).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rustok_api::context::scope_matches;

    #[test]
    fn nested_app_scope_contains_only_its_namespace() {
        let allowed = vec!["ai:providers:*".to_string()];
        assert!(scope_matches(&allowed, "ai:providers:read"));
        assert!(!scope_matches(&allowed, "ai:tasks:text:read"));
    }
}
