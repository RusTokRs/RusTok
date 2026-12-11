//! Default SuperAdmin Initializer
//!
//! Creates the default SuperAdmin user on first startup when configured
//! via environment. An already-existing account is never modified: if an
//! operator demoted or disabled it (for example during incident
//! response), a restart must not silently undo that decision.
//!
//! ## Configuration (env vars, in priority order)
//!
//! | Variable                | Fallback             | Default           |
//! |-------------------------|----------------------|-------------------|
//! | `SUPERADMIN_EMAIL`      | `SEED_ADMIN_EMAIL`   | *(required)*      |
//! | `SUPERADMIN_PASSWORD`   | `SEED_ADMIN_PASSWORD`| *(required)*      |
//! | `SUPERADMIN_TENANT_SLUG`| `SEED_TENANT_SLUG`   | `"default"`       |
//! | `SUPERADMIN_TENANT_NAME`| `SEED_TENANT_NAME`   | `"Default"`       |
//!
//! If neither primary nor fallback env var is set for email/password,
//! the initializer skips silently (no superadmin will be created).

use crate::auth::AuthConfig;
use crate::error::Result;
use crate::models::users;
use crate::services::auth_lifecycle::{AuthLifecycleError, AuthLifecycleService};
use crate::services::event_bus::transactional_event_bus_from_context;
use crate::services::rbac_service::RbacService;
use crate::services::server_runtime_context::ServerRuntimeContext;
use rustok_core::tenant_validation::TenantIdentifierValidator;
use rustok_tenant::{CreateTenantInput, TenantError, TenantService};
use uuid::Uuid;

fn env_value(
    key: &str,
    value: std::result::Result<String, std::env::VarError>,
) -> Result<Option<String>> {
    match value {
        Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
        Ok(_) | Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(crate::error::Error::Message(format!(
            "FATAL: env var {key} must be valid UTF-8."
        ))),
    }
}

fn env_first(primary: &str, fallback: &str) -> Result<Option<String>> {
    if let Some(value) = env_value(primary, std::env::var(primary))? {
        return Ok(Some(value));
    }
    env_value(fallback, std::env::var(fallback))
}

pub async fn ensure_default_superadmin(
    ctx: &ServerRuntimeContext,
    auth_config: &AuthConfig,
) -> Result<()> {
    let Some(email) = env_first("SUPERADMIN_EMAIL", "SEED_ADMIN_EMAIL")? else {
        tracing::debug!("SUPERADMIN_EMAIL not set — skipping default superadmin setup");
        return Ok(());
    };

    let Some(password) = env_first("SUPERADMIN_PASSWORD", "SEED_ADMIN_PASSWORD")? else {
        tracing::warn!("SUPERADMIN_EMAIL is set but SUPERADMIN_PASSWORD is missing — skipping");
        return Ok(());
    };

    let tenant_slug = env_first("SUPERADMIN_TENANT_SLUG", "SEED_TENANT_SLUG")?
        .unwrap_or_else(|| "default".to_string());

    let tenant_name = env_first("SUPERADMIN_TENANT_NAME", "SEED_TENANT_NAME")?
        .unwrap_or_else(|| "Default".to_string());

    ensure_configured_superadmin_with_policy(
        ctx,
        &email,
        &password,
        &tenant_name,
        &tenant_slug,
        auth_config.min_password_length(),
    )
    .await
}

#[cfg(test)]
async fn ensure_configured_superadmin(
    ctx: &ServerRuntimeContext,
    email: &str,
    password: &str,
    tenant_name: &str,
    tenant_slug: &str,
) -> Result<()> {
    ensure_configured_superadmin_with_policy(
        ctx,
        email,
        password,
        tenant_name,
        tenant_slug,
        crate::auth::DEFAULT_MIN_PASSWORD_LENGTH_CHARS,
    )
    .await
}

async fn ensure_configured_superadmin_with_policy(
    ctx: &ServerRuntimeContext,
    email: &str,
    password: &str,
    tenant_name: &str,
    tenant_slug: &str,
    min_password_length: usize,
) -> Result<()> {
    // The lookup must use exactly the identity that account creation persists.
    // Check for an existing account before validating new credentials, then
    // validate before tenant creation so invalid bootstrap config has no
    // provisioning side effects.
    let email = crate::auth::normalize_email(email).map_err(AuthLifecycleError::from)?;
    let tenant_slug = TenantIdentifierValidator::validate_slug(tenant_slug).map_err(|error| {
        crate::error::Error::Validation(format!("Invalid bootstrap tenant slug: {error}"))
    })?;
    let tenants = TenantService::new(ctx.db_clone());
    let existing_tenant_id = find_bootstrap_tenant_id(&tenants, &tenant_slug).await?;

    if let Some(tenant_id) = existing_tenant_id
        && let Some(user) = users::Entity::find_by_email(ctx.db(), tenant_id, &email).await?
    {
        observe_existing_superadmin(ctx, &tenant_slug, &user).await?;
        return Ok(());
    }

    if let Err(error) = crate::auth::validate_password_policy(password, min_password_length) {
        // Another replica may have provisioned the exact identity after the
        // first lookup. Preserve bootstrap idempotence without creating a
        // tenant solely to discover that the configured password is invalid.
        if let Some(tenant_id) = find_bootstrap_tenant_id(&tenants, &tenant_slug).await?
            && let Some(user) = users::Entity::find_by_email(ctx.db(), tenant_id, &email).await?
        {
            observe_existing_superadmin(ctx, &tenant_slug, &user).await?;
            return Ok(());
        }
        return Err(AuthLifecycleError::from(error).into());
    }

    let tenant_id = match existing_tenant_id {
        Some(tenant_id) => tenant_id,
        None => {
            let (tenant, _) = TenantService::with_event_bus(
                ctx.db_clone(),
                transactional_event_bus_from_context(ctx),
            )
            .ensure_tenant(CreateTenantInput {
                name: tenant_name.to_owned(),
                slug: tenant_slug.clone(),
                domain: None,
            })
            .await
            .map_err(|error| {
                crate::error::Error::Message(format!("Default tenant provisioning failed: {error}"))
            })?;
            tenant.id
        }
    };

    let result = AuthLifecycleService::create_bootstrap_user_runtime(
        ctx,
        tenant_id,
        &email,
        password,
        Some("Super Admin".to_string()),
        rustok_core::UserRole::SuperAdmin,
        Some(rustok_core::UserStatus::Active),
        min_password_length,
    )
    .await;

    finish_superadmin_creation(ctx, tenant_id, &tenant_slug, &email, result).await
}

async fn find_bootstrap_tenant_id(tenants: &TenantService, slug: &str) -> Result<Option<Uuid>> {
    match tenants.get_tenant_by_slug(slug).await {
        Ok(tenant) => Ok(Some(tenant.id)),
        Err(TenantError::NotFound) => Ok(None),
        Err(TenantError::Database(error)) => Err(error.into()),
        Err(error) => Err(crate::error::Error::Message(format!(
            "Bootstrap tenant lookup failed: {error}"
        ))),
    }
}

async fn finish_superadmin_creation(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
    tenant_slug: &str,
    email: &str,
    result: std::result::Result<users::Model, AuthLifecycleError>,
) -> Result<()> {
    match result {
        Ok(user) => {
            tracing::info!(
                tenant = %tenant_slug,
                user_id = %user.id,
                "Default superadmin created"
            );
            Ok(())
        }
        Err(AuthLifecycleError::EmailAlreadyExists) => {
            // The account-creation transaction has ended. Re-read the exact
            // tenant/email identity on the database connection, not the
            // failed transaction. Another replica may have won the race.
            // An existing account is never repaired or elevated by bootstrap.
            let user = users::Entity::find_by_email(ctx.db(), tenant_id, email)
                .await?
                .ok_or(AuthLifecycleError::EmailAlreadyExists)?;
            observe_existing_superadmin(ctx, tenant_slug, &user).await
        }
        Err(error) => Err(error.into()),
    }
}

async fn observe_existing_superadmin(
    ctx: &ServerRuntimeContext,
    tenant_slug: &str,
    user: &users::Model,
) -> Result<()> {
    let role = RbacService::get_user_role(ctx.db(), &user.tenant_id, &user.id).await?;
    if role == rustok_core::UserRole::SuperAdmin {
        if ctx.settings().features.email_verification && user.email_verified_at.is_none() {
            tracing::warn!(
                tenant_id = %user.tenant_id,
                user_id = %user.id,
                error_code = "bootstrap_superadmin_email_unverified",
                "Existing bootstrap SuperAdmin remains unverified; bootstrap does not rewrite existing identities"
            );
        }
        tracing::debug!(
            tenant = %tenant_slug,
            user_id = %user.id,
            "Default superadmin already exists"
        );
    } else {
        tracing::warn!(
            tenant = %tenant_slug,
            user_id = %user.id,
            current_role = %role,
            "Configured superadmin account exists without the SuperAdmin role; leaving it unchanged (recovery is an explicit admin action)"
        );
    }
    Ok(())
}

#[cfg(test)]
mod env_value_tests {
    use super::env_value;

    #[test]
    fn missing_and_empty_optional_environment_values_are_absent() {
        assert_eq!(
            env_value("SUPERADMIN_EMAIL", Ok("  ".to_string())).expect("empty is absent"),
            None
        );
        assert_eq!(
            env_value("SUPERADMIN_EMAIL", Err(std::env::VarError::NotPresent))
                .expect("missing is absent"),
            None
        );
        assert_eq!(
            env_value("SUPERADMIN_EMAIL", Ok("admin@example.test".to_string()))
                .expect("valid value"),
            Some("admin@example.test".to_string())
        );
    }

    #[test]
    fn non_unicode_optional_environment_values_fail_closed() {
        let error = env_value(
            "SUPERADMIN_EMAIL",
            Err(std::env::VarError::NotUnicode(std::ffi::OsString::from(
                "invalid",
            ))),
        )
        .expect_err("non-Unicode configuration must not silently fall back");
        assert!(error.to_string().contains("SUPERADMIN_EMAIL"));
        assert!(error.to_string().contains("valid UTF-8"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::settings::RustokSettings;
    use crate::models::tenants;
    use crate::services::event_bus::outbox_test_context;
    use rustok_core::{UserRole, UserStatus};
    use rustok_migrations::SqliteTestMigrator;
    use rustok_outbox::entity as sys_events;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter};

    async fn test_context() -> ServerRuntimeContext {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        outbox_test_context(db, RustokSettings::default())
    }

    #[tokio::test]
    async fn normalized_existing_account_is_never_modified_by_bootstrap() {
        let ctx = test_context().await;
        let tenant = tenants::ActiveModel::new("Seed tenant", "seed-tenant")
            .insert(ctx.db())
            .await
            .expect("tenant");
        let existing = AuthLifecycleService::create_user_runtime(
            &ctx,
            tenant.id,
            "seed@example.test",
            "OriginalPassword123!",
            Some("Existing account".to_string()),
            UserRole::Customer,
            Some(UserStatus::Inactive),
            crate::auth::DEFAULT_MIN_PASSWORD_LENGTH_CHARS,
        )
        .await
        .expect("existing user");

        ensure_configured_superadmin(
            &ctx,
            "  SEED@EXAMPLE.TEST  ",
            "short",
            "Seed tenant",
            "  SEED-TENANT  ",
        )
        .await
        .expect("normalized existing account is an idempotent success");

        let actual = users::Entity::find_by_email(ctx.db(), tenant.id, "seed@example.test")
            .await
            .expect("read user")
            .expect("existing user");
        assert_eq!(actual.id, existing.id);
        assert_eq!(actual.status, UserStatus::Inactive);
        assert_eq!(actual.password_hash, existing.password_hash);
        assert_eq!(actual.name, existing.name);
        assert_eq!(actual.email_verified_at, existing.email_verified_at);
        assert_eq!(
            RbacService::get_user_role(ctx.db(), &tenant.id, &actual.id)
                .await
                .expect("role"),
            UserRole::Customer
        );
    }

    #[tokio::test]
    async fn duplicate_creation_recovers_only_an_existing_exact_identity() {
        let ctx = test_context().await;
        let tenant = tenants::ActiveModel::new("Race tenant", "race-tenant")
            .insert(ctx.db())
            .await
            .expect("tenant");
        let other = tenants::ActiveModel::new("Other tenant", "other-tenant")
            .insert(ctx.db())
            .await
            .expect("other tenant");
        // Model the winning transaction as already committed when the losing
        // creation returns its typed duplicate-email error.
        let winner = AuthLifecycleService::create_user_runtime(
            &ctx,
            tenant.id,
            "race@example.test",
            "OriginalPassword123!",
            None,
            UserRole::Customer,
            Some(UserStatus::Inactive),
            crate::auth::DEFAULT_MIN_PASSWORD_LENGTH_CHARS,
        )
        .await
        .expect("winning account");
        finish_superadmin_creation(
            &ctx,
            tenant.id,
            "race-tenant",
            &winner.email,
            Err(AuthLifecycleError::EmailAlreadyExists),
        )
        .await
        .expect("committed same-tenant identity resolves the conflict");
        let actual = users::Entity::find_by_email(ctx.db(), tenant.id, &winner.email)
            .await
            .expect("read")
            .expect("winner");
        assert_eq!(actual.id, winner.id);
        assert_eq!(actual.status, UserStatus::Inactive);
        assert_eq!(actual.password_hash, winner.password_hash);
        assert_eq!(
            RbacService::get_user_role(ctx.db(), &tenant.id, &winner.id)
                .await
                .expect("role"),
            UserRole::Customer
        );

        assert!(
            finish_superadmin_creation(
                &ctx,
                other.id,
                "other-tenant",
                &winner.email,
                Err(AuthLifecycleError::EmailAlreadyExists),
            )
            .await
            .is_err()
        );
        assert!(
            finish_superadmin_creation(
                &ctx,
                tenant.id,
                "race-tenant",
                &winner.email,
                Err(AuthLifecycleError::Internal(
                    crate::error::Error::InternalServerError
                )),
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn default_superadmin_bootstrap_publishes_registration_event_and_verifies_mailbox() {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let mut settings = RustokSettings::default();
        settings.features.email_verification = true;
        let ctx = outbox_test_context(db, settings);
        for slug in ["  BOOTSTRAP-TENANT  ", "bootstrap-tenant"] {
            ensure_configured_superadmin(
                &ctx,
                "bootstrap-admin@example.test",
                "StrongBootstrapPassword123!",
                "Bootstrap tenant",
                slug,
            )
            .await
            .expect("bootstrap superadmin");
        }
        let tenant = TenantService::new(ctx.db_clone())
            .get_tenant_by_slug("bootstrap-tenant")
            .await
            .expect("bootstrap tenant exists");
        assert_eq!(tenant.slug, "bootstrap-tenant");

        let user =
            users::Entity::find_by_email(ctx.db(), tenant.id, "bootstrap-admin@example.test")
                .await
                .expect("read bootstrap superadmin")
                .expect("bootstrap superadmin exists");
        assert!(
            user.is_email_verified(),
            "operator-provisioned SuperAdmin must start with a verified mailbox"
        );

        let events = sys_events::Entity::find()
            .filter(sys_events::Column::TenantId.eq(tenant.id))
            .all(ctx.db())
            .await
            .expect("bootstrap outbox events");
        let mut event_types: Vec<_> = events
            .iter()
            .map(|event| event.event_type.as_str())
            .collect();
        event_types.sort_unstable();
        assert_eq!(event_types, ["tenant.created", "user.account_registered"]);
    }

    #[tokio::test]
    async fn superadmin_bootstrap_honors_the_configured_password_minimum() {
        let ctx = test_context().await;
        let result = ensure_configured_superadmin_with_policy(
            &ctx,
            "policy-admin@example.test",
            "Password123!",
            "Policy tenant",
            "policy-tenant",
            16,
        )
        .await;
        assert!(
            result.is_err(),
            "bootstrap must enforce the live AuthConfig password minimum"
        );
        assert!(
            matches!(
                TenantService::new(ctx.db_clone())
                    .get_tenant_by_slug("policy-tenant")
                    .await,
                Err(TenantError::NotFound)
            ),
            "invalid bootstrap credentials must not provision a tenant"
        );
    }

    #[tokio::test]
    async fn invalid_password_does_not_provision_a_tenant() {
        let ctx = test_context().await;
        assert!(
            ensure_configured_superadmin(
                &ctx,
                "bootstrap-admin@example.test",
                "short",
                "Invalid password tenant",
                "invalid-password-tenant",
            )
            .await
            .is_err()
        );
        assert!(matches!(
            TenantService::new(ctx.db_clone())
                .get_tenant_by_slug("invalid-password-tenant")
                .await,
            Err(TenantError::NotFound)
        ));
    }

    #[tokio::test]
    async fn invalid_email_does_not_provision_a_tenant() {
        let ctx = test_context().await;
        assert!(
            ensure_configured_superadmin(
                &ctx,
                "not-an-email",
                "OriginalPassword123!",
                "Invalid tenant",
                "invalid-seed-tenant",
            )
            .await
            .is_err()
        );
        assert!(matches!(
            TenantService::new(ctx.db_clone())
                .get_tenant_by_slug("invalid-seed-tenant")
                .await,
            Err(TenantError::NotFound)
        ));
    }
}
