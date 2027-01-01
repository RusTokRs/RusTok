use async_graphql::{
    ComplexObject, Context, Enum, InputObject, Json, Result, SimpleObject, dataloader::DataLoader,
};
use rustok_api::graphql::{GraphQLError, PageInfo};
use rustok_api::module_composition::{ModuleDeploymentSurfaceView, ModuleDeploymentView};
use rustok_api::{
    ArtifactBindingExecutionAuditEntry, ArtifactUiContributionView,
    ArtifactUiContributionViewContent, ArtifactUiSurface as ArtifactUiSurfaceContract,
    ModuleCompositionSnapshotView, ModuleEffectivePolicyDecisionView,
    ModuleEffectivePolicyDenialReasonView, ModuleEffectivePolicyView, Permission,
    PlatformBuildSnapshot, PlatformBuildStage, PlatformBuildStatus, PlatformDeploymentProfile,
    StaticInstalledModuleView, StaticModuleRegistryView, StaticTenantModuleView,
};
use rustok_core::{UserRole, UserStatus};
use sea_orm::DatabaseConnection;
use std::fmt::Display;
use std::str::FromStr;
use uuid::Uuid;

use crate::common::RequestContext;
use crate::graphql::loaders::{PrimaryUserRoleLoader, TenantNameLoader};
use crate::models::users;
use crate::services::flex_attached_values::FlexAttachedValuesService;
use crate::services::module_lifecycle::ModuleLifecycleStateSnapshot;
use crate::services::rbac_service::RbacService;
use rustok_build::BuildEvent;
use rustok_build::build::{BuildStage, BuildStatus};

#[derive(SimpleObject, Clone)]
#[graphql(complex)]
pub struct Tenant {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
}

#[derive(SimpleObject)]
pub struct EnabledSiteLanguage {
    pub locale: String,
    pub name: String,
    pub native_name: String,
}

#[derive(SimpleObject)]
pub struct SiteLanguageSelection {
    pub default_locale: String,
    pub hide_locale_prefix: bool,
    pub enabled_languages: Vec<EnabledSiteLanguage>,
}

#[ComplexObject]
impl Tenant {
    /// Public language options for the resolved delivery surface. A selected
    /// Channel owns its configured languages and default.
    async fn site_language_selection(&self, ctx: &Context<'_>) -> Result<SiteLanguageSelection> {
        use rustok_api::{PortActor, PortContext};
        let runtime =
            ctx.data::<crate::services::server_runtime_context::ServerRuntimeContext>()?;
        let channel_proof = ctx.data_opt::<rustok_channel_ports::ChannelLocaleProjection>();
        if let Some(proof) = channel_proof {
            let channel = ctx
                .data_opt::<rustok_api::ChannelContext>()
                .ok_or_else(|| {
                    <async_graphql::Error as GraphQLError>::internal_error(
                        "Channel language scope missing",
                    )
                })?;
            let admission = ctx
                .data_opt::<rustok_api::SiteLocaleAdmission>()
                .ok_or_else(|| {
                    <async_graphql::Error as GraphQLError>::internal_error(
                        "Channel language admission missing",
                    )
                })?;
            if channel.tenant_id != self.id
                || !channel.is_active
                || !proof.is_active
                || proof
                    .verify_scope(self.id, channel.id, Some(&channel.slug))
                    .is_err()
                || admission.default_locale() != proof.configuration.policy.default_locale.as_str()
                || !admission.enabled_locales().eq(proof
                    .configuration
                    .policy
                    .locales
                    .iter()
                    .map(|tag| tag.as_str()))
            {
                return Err(<async_graphql::Error as GraphQLError>::internal_error(
                    "Channel language scope mismatch",
                ));
            }
        }
        let delivery = ctx
            .data_opt::<std::sync::Arc<crate::middleware::locale::SiteLanguageMetadata>>()
            .zip(ctx.data_opt::<rustok_api::SiteLocaleAdmission>());
        if delivery.is_some_and(|(metadata, _)| metadata.tenant_id != self.id)
            || ctx
                .data_opt::<rustok_api::ChannelContext>()
                .is_some_and(|channel| channel.tenant_id != self.id || !channel.is_active)
        {
            return Err(<async_graphql::Error as GraphQLError>::internal_error(
                "Site language scope mismatch",
            ));
        }
        // Site-wide URL defaults belong to the selected Modules settings
        // capability, not Tenant's native service or its language cache.
        let read_prefix = || async {
            type Reader = rustok_api::SharedStaticModuleSettingsReader;
            let unavailable = || {
                rustok_api::PortError::unavailable(
                    "channel.url_settings_unavailable",
                    "Channel URL preference unavailable",
                )
            };
            let host = crate::services::host_runtime::host_runtime_context_from_context(runtime)
                .map_err(|_| unavailable())?;
            let reader = host
                .shared_get::<Option<Reader>>()
                .unwrap_or_else(|| host.shared_get::<Reader>())
                .ok_or_else(unavailable)?;
            let snapshot = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                reader.settings(self.id, "channel"),
            )
            .await
            .map_err(|_| unavailable())??;
            if snapshot
                .as_ref()
                .is_some_and(|record| !record.settings.is_object())
            {
                return Err(unavailable());
            }
            Ok(snapshot
                .filter(|record| record.enabled != Some(false))
                .is_some_and(|record| {
                    rustok_api::request::hide_storefront_locale_prefix(&record.settings)
                }))
        };
        let prefix = match delivery {
            Some((metadata, _)) => metadata
                .hide_locale_prefix
                .get_or_try_init(read_prefix)
                .await
                .copied(),
            None => read_prefix().await,
        };
        let global_hide_locale_prefix = match prefix {
            Ok(hide) => hide,
            Err(_) => {
                // Keep the known language projection usable and fall back to
                // the existing prefixed URLs if the optional setting cannot be read.
                tracing::warn!("Site URL policy unavailable; keeping language prefixes");
                false
            }
        };
        let hide_locale_prefix = if let Some(channel) = ctx.data_opt::<rustok_api::ChannelContext>()
        {
            use rustok_channel_ports::{
                CHANNEL_LOCALE_PREFIX_READ_CLAIM, ChannelLocalePrefixReadPort,
            };
            let provider = ctx
                .data_opt::<crate::services::server_runtime_context::ServerRuntimeContext>()
                .and_then(|runtime| {
                    crate::services::host_runtime::host_runtime_context_from_context(runtime).ok()
                })
                .and_then(|host| {
                    host.shared_get::<std::sync::Arc<dyn ChannelLocalePrefixReadPort>>()
                });
            let context = PortContext::new(
                self.id.to_string(),
                PortActor::service("rustok-server.site-language-selection"),
                rustok_api::PLATFORM_FALLBACK_LOCALE,
                format!("site-language-selection:{}", self.id),
            )
            .with_deadline(std::time::Duration::from_secs(2))
            .with_claim(CHANNEL_LOCALE_PREFIX_READ_CLAIM);
            match provider {
                Some(port) => match port.hide_locale_prefix(context, channel).await {
                    Ok(override_mode) => override_mode.unwrap_or(global_hide_locale_prefix),
                    Err(_) => {
                        tracing::warn!("Channel URL policy unavailable; keeping language prefixes");
                        false
                    }
                },
                None => {
                    tracing::warn!("Channel URL policy not configured; keeping language prefixes");
                    false
                }
            }
        } else {
            global_hide_locale_prefix
        };
        if let Some(proof) = channel_proof {
            return Ok(channel_language_selection(
                &proof.configuration.policy,
                hide_locale_prefix,
            ));
        }
        if let Some((metadata, admission)) = delivery {
            return Ok(delivery_language_selection(
                metadata,
                admission,
                hide_locale_prefix,
            ));
        }
        if let Some(channel) = ctx.data_opt::<rustok_api::ChannelContext>() {
            let configuration =
                crate::middleware::locale::read_channel_locale_configuration(runtime, channel)
                    .await
                    .map_err(|_| {
                        <async_graphql::Error as GraphQLError>::internal_error(
                            "Channel language selection is unavailable",
                        )
                    })?;
            return Ok(channel_language_selection(
                &configuration.policy,
                hide_locale_prefix,
            ));
        }
        let policy = crate::middleware::locale::read_tenant_locale_policy(runtime, self.id)
            .await
            .map_err(|error| {
                tracing::warn!(%error, "Site language selection read failed");
                <async_graphql::Error as GraphQLError>::internal_error(
                    "Site language selection is temporarily unavailable",
                )
            })?;
        tenant_language_selection(policy, hide_locale_prefix)
    }

    /// Tenant-wide language options for authoring; never narrowed by a publication channel.
    async fn tenant_language_selection(&self, ctx: &Context<'_>) -> Result<SiteLanguageSelection> {
        let runtime =
            ctx.data::<crate::services::server_runtime_context::ServerRuntimeContext>()?;
        let policy = crate::middleware::locale::read_tenant_locale_policy(runtime, self.id)
            .await
            .map_err(|_| {
                <async_graphql::Error as GraphQLError>::internal_error(
                    "Tenant language selection is unavailable",
                )
            })?;
        tenant_language_selection(policy, false)
    }
}

fn channel_language_selection(
    policy: &rustok_channel_ports::ChannelLocalePolicy,
    hide_locale_prefix: bool,
) -> SiteLanguageSelection {
    SiteLanguageSelection {
        default_locale: policy.default_locale.as_str().to_owned(),
        hide_locale_prefix,
        enabled_languages: policy
            .locales
            .iter()
            .map(|locale| {
                let tag = locale.as_str().to_owned();
                EnabledSiteLanguage {
                    locale: tag.clone(),
                    name: tag.clone(),
                    native_name: tag,
                }
            })
            .collect(),
    }
}

fn delivery_language_selection(
    metadata: &crate::middleware::locale::SiteLanguageMetadata,
    admission: &rustok_api::SiteLocaleAdmission,
    hide_locale_prefix: bool,
) -> SiteLanguageSelection {
    SiteLanguageSelection {
        default_locale: admission.default_locale().to_owned(),
        hide_locale_prefix,
        enabled_languages: admission
            .enabled_locales()
            .map(|tag| {
                let labels = metadata.labels.get(tag);
                EnabledSiteLanguage {
                    locale: tag.to_owned(),
                    name: labels.map_or_else(|| tag.to_owned(), |(name, _)| name.clone()),
                    native_name: labels
                        .map_or_else(|| tag.to_owned(), |(_, native)| native.clone()),
                }
            })
            .collect(),
    }
}

fn tenant_language_selection(
    policy: rustok_tenant_ports::TenantLocalePolicyProjection,
    hide_locale_prefix: bool,
) -> Result<SiteLanguageSelection> {
    // Independent (still Tenant-backed) authoring is pending the coordinated
    // host cutover. Do not weaken its existing default-only/validated semantics.
    if policy.locales.is_empty() && policy.revision >= 0 {
        let tag = policy.default_locale.into_inner();
        return Ok(SiteLanguageSelection {
            default_locale: tag.clone(),
            hide_locale_prefix,
            enabled_languages: vec![EnabledSiteLanguage {
                locale: tag.clone(),
                name: tag.clone(),
                native_name: tag,
            }],
        });
    }
    let scope = policy.tenant_id;
    let policy = policy.into_validated_policy(scope).map_err(|_| {
        <async_graphql::Error as GraphQLError>::internal_error(
            "Authoring language selection is unavailable",
        )
    })?;
    let enabled_languages = policy
        .locales
        .into_iter()
        .filter(|row| row.is_enabled)
        .map(|row| EnabledSiteLanguage {
            locale: row.locale.into_inner(),
            name: row.name,
            native_name: row.native_name,
        })
        .collect();
    Ok(SiteLanguageSelection {
        default_locale: policy.default_locale.into_inner(),
        hide_locale_prefix,
        enabled_languages,
    })
}

#[derive(SimpleObject, Debug, Clone)]
#[graphql(complex)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub name: Option<String>,
    pub status: String,
    pub created_at: String,
    #[graphql(skip)]
    pub tenant_id: Uuid,
    #[graphql(skip)]
    pub metadata: serde_json::Value,
    /// Owner-issued mutation projection, not a live read or a fresh grant.
    #[graphql(skip)]
    pub(crate) mutation_projection: Option<(String, Option<String>)>,
}

#[derive(Enum, Copy, Clone, Debug, Eq, PartialEq)]
#[graphql(rename_items = "SCREAMING_SNAKE_CASE")]
pub enum GqlUserRole {
    SuperAdmin,
    Admin,
    Manager,
    Customer,
}

impl From<GqlUserRole> for UserRole {
    fn from(role: GqlUserRole) -> Self {
        match role {
            GqlUserRole::SuperAdmin => UserRole::SuperAdmin,
            GqlUserRole::Admin => UserRole::Admin,
            GqlUserRole::Manager => UserRole::Manager,
            GqlUserRole::Customer => UserRole::Customer,
        }
    }
}

#[derive(Enum, Copy, Clone, Debug, Eq, PartialEq)]
#[graphql(rename_items = "SCREAMING_SNAKE_CASE")]
pub enum GqlUserStatus {
    Active,
    Inactive,
    Banned,
}

impl From<GqlUserStatus> for UserStatus {
    fn from(status: GqlUserStatus) -> Self {
        match status {
            GqlUserStatus::Active => UserStatus::Active,
            GqlUserStatus::Inactive => UserStatus::Inactive,
            GqlUserStatus::Banned => UserStatus::Banned,
        }
    }
}

#[derive(InputObject, Debug, Clone)]
pub struct UsersFilter {
    /// Match a persisted role membership by exact tenant role slug.
    pub role_slug: Option<String>,
    pub status: Option<GqlUserStatus>,
}

#[derive(InputObject, Debug, Clone)]
pub struct CreateUserInput {
    pub email: String,
    pub password: String,
    pub name: Option<String>,
    /// Omit for the default Customer role; explicit choices require the original UUID and slug.
    pub role_target: Option<UserRoleTargetInput>,
    pub status: Option<GqlUserStatus>,
    /// Optional custom fields validated against the tenant's active schema.
    pub custom_fields: Option<serde_json::Value>,
}

#[derive(InputObject, Debug, Clone)]
pub struct IssueUserInviteInput {
    pub email: String,
    /// Legacy slug-only invocation. New clients should send roleTarget instead.
    pub role: Option<String>,
    /// Exact UUID and canonical slug from inviteRoleChoices. Omit both fields for Customer.
    pub role_target: Option<UserRoleTargetInput>,
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
#[graphql(name = "UserInviteStatus")]
pub enum GqlUserInviteStatus {
    Issued,
    Used,
    Expired,
    Revoked,
}

impl From<rustok_auth::UserInviteStatus> for GqlUserInviteStatus {
    fn from(status: rustok_auth::UserInviteStatus) -> Self {
        match status {
            rustok_auth::UserInviteStatus::Issued => Self::Issued,
            rustok_auth::UserInviteStatus::Used => Self::Used,
            rustok_auth::UserInviteStatus::Expired => Self::Expired,
            rustok_auth::UserInviteStatus::Revoked => Self::Revoked,
        }
    }
}

impl From<GqlUserInviteStatus> for rustok_auth::UserInviteStatus {
    fn from(status: GqlUserInviteStatus) -> Self {
        match status {
            GqlUserInviteStatus::Issued => Self::Issued,
            GqlUserInviteStatus::Used => Self::Used,
            GqlUserInviteStatus::Expired => Self::Expired,
            GqlUserInviteStatus::Revoked => Self::Revoked,
        }
    }
}

#[derive(SimpleObject, Debug, Clone)]
pub struct UserInviteLedgerPage {
    pub items: Vec<UserInvite>,
    pub next_after: Option<Uuid>,
}

impl From<rustok_auth::UserInviteLedgerPage> for UserInviteLedgerPage {
    fn from(page: rustok_auth::UserInviteLedgerPage) -> Self {
        Self {
            items: page.items.into_iter().map(UserInvite::from).collect(),
            next_after: page.next_after,
        }
    }
}

#[derive(SimpleObject, Debug, Clone)]
pub struct UserInvite {
    pub status: GqlUserInviteStatus,
    pub id: Uuid,
    pub email: String,
    pub role: String,
    pub issued_by: Option<Uuid>,
    pub expires_at: String,
    pub revoked_at: Option<String>,
    pub created_at: String,
    pub consumed_at: Option<String>,
}

impl From<rustok_auth::UserInviteRecord> for UserInvite {
    fn from(record: rustok_auth::UserInviteRecord) -> Self {
        Self {
            status: record.status.into(),
            id: record.id,
            email: record.email,
            role: record.role,
            issued_by: record.issued_by,
            expires_at: record.expires_at.to_rfc3339(),
            revoked_at: record.revoked_at.map(|value| value.to_rfc3339()),
            created_at: record.created_at.to_rfc3339(),
            consumed_at: record.consumed_at.map(|value| value.to_rfc3339()),
        }
    }
}

/// The plaintext token is returned exactly once, to the issuing
/// administrator; only its SHA-256 digest is persisted.
#[derive(SimpleObject, Debug, Clone)]
pub struct IssuedUserInvite {
    pub invite: UserInvite,
    pub token: String,
}

#[derive(SimpleObject, Debug, Clone)]
pub struct UserRoleChoice {
    pub id: uuid::Uuid,
    pub slug: String,
    pub display_name: String,
}

impl From<rustok_auth::UserRoleChoice> for UserRoleChoice {
    fn from(role: rustok_auth::UserRoleChoice) -> Self {
        Self {
            id: role.id,
            slug: role.slug,
            display_name: role.display_name,
        }
    }
}

#[derive(InputObject, Debug, Clone)]
pub struct UserRoleTargetInput {
    pub id: uuid::Uuid,
    pub slug: String,
}

impl From<UserRoleTargetInput> for rustok_auth::UserRoleTarget {
    fn from(target: UserRoleTargetInput) -> Self {
        Self {
            id: target.id,
            slug: target.slug,
        }
    }
}

#[derive(InputObject, Debug, Clone)]
pub struct UpdateUserInput {
    pub email: Option<String>,
    pub password: Option<String>,
    pub name: Option<String>,
    #[graphql(deprecation = "Use roleTarget with the persisted role UUID and slug")]
    pub role: Option<GqlUserRole>,
    /// Exact persisted destination. Required to change a role.
    pub role_target: Option<UserRoleTargetInput>,
    pub status: Option<GqlUserStatus>,
    /// Optional custom fields patch — merged into existing metadata.
    pub custom_fields: Option<serde_json::Value>,
}

impl UpdateUserInput {
    pub(crate) fn into_command(
        self,
        id: uuid::Uuid,
    ) -> std::result::Result<rustok_auth::UpdateUserCommand, &'static str> {
        if self.role.is_some() {
            return Err("Role changes require roleTarget with a persisted role UUID and slug");
        }
        Ok(rustok_auth::UpdateUserCommand {
            id,
            email: self.email,
            password: self.password,
            name: self.name,
            role_target: self.role_target.map(Into::into),
            status: self
                .status
                .map(|status| rustok_core::UserStatus::from(status).to_string()),
            custom_fields: self.custom_fields,
        })
    }
}

#[cfg(test)]
mod update_user_input_tests {
    use super::*;
    use async_graphql::{InputType, value};

    #[test]
    fn legacy_role_is_rejected_without_discarding_it_silently() {
        let input = UpdateUserInput::parse(Some(value!({
            "name": "New name",
            "role": "MANAGER",
        })))
        .expect("legacy input remains visible for migration");

        assert_eq!(
            input.into_command(uuid::Uuid::new_v4()),
            Err("Role changes require roleTarget with a persisted role UUID and slug")
        );
    }

    #[test]
    fn users_filter_accepts_a_custom_role_slug() {
        let filter = UsersFilter::parse(Some(value!({ "roleSlug": "warehouse-editor" })))
            .expect("custom slug directory filter parses");
        assert_eq!(filter.role_slug.as_deref(), Some("warehouse-editor"));
        assert!(filter.status.is_none());
    }

    #[test]
    fn create_user_accepts_an_exact_custom_role_or_an_omitted_default() {
        let id = uuid::Uuid::new_v4();
        let explicit = CreateUserInput::parse(Some(value!({
            "email": "member@example.test",
            "password": "fixture-only-password",
            "roleTarget": { "id": id.to_string(), "slug": "tenant-editor" },
        })))
        .expect("exact custom role target parses for creation");
        assert_eq!(
            explicit.role_target.map(rustok_auth::UserRoleTarget::from),
            Some(rustok_auth::UserRoleTarget {
                id,
                slug: "tenant-editor".into()
            }),
        );

        let default_role = CreateUserInput::parse(Some(value!({
            "email": "member@example.test",
            "password": "fixture-only-password",
        })))
        .expect("creation may use the default role");
        assert!(default_role.role_target.is_none());
    }

    #[test]
    fn typed_role_target_and_profile_only_updates_remain_distinct() {
        let user_id = uuid::Uuid::new_v4();
        let role_id = uuid::Uuid::new_v4();
        let input = UpdateUserInput::parse(Some(value!({
            "roleTarget": { "id": role_id.to_string(), "slug": "tenant-editor" },
        })))
        .expect("exact role input parses");
        let command = input
            .into_command(user_id)
            .expect("exact role input is valid");
        assert_eq!(command.id, user_id);
        assert_eq!(
            command.role_target,
            Some(rustok_auth::UserRoleTarget {
                id: role_id,
                slug: "tenant-editor".into(),
            })
        );

        let profile = UpdateUserInput::parse(Some(value!({ "name": "New name" })))
            .expect("profile input parses")
            .into_command(user_id)
            .expect("profile input is valid");
        assert_eq!(profile.name.as_deref(), Some("New name"));
        assert!(profile.role_target.is_none());
    }
}

#[ComplexObject]
impl User {
    async fn display_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.email.clone())
    }

    async fn role(&self, ctx: &Context<'_>) -> Result<String> {
        if let Some((role, _)) = &self.mutation_projection {
            return Ok(role.clone());
        }
        rustok_api::graphql::require_live_graphql_read(ctx, self.tenant_id).await?;
        let loader = ctx
            .data::<DataLoader<PrimaryUserRoleLoader>>()
            .map_err(|_| {
                <async_graphql::Error as GraphQLError>::internal_error(
                    "Unable to resolve user role",
                )
            })?;
        if loader.loader().tenant_id() != self.tenant_id {
            return Err(<async_graphql::Error as GraphQLError>::permission_denied(
                "Read must use the authenticated tenant",
            ));
        }
        let role = loader.load_one(self.id).await?;
        rustok_api::graphql::require_live_graphql_read(ctx, self.tenant_id).await?;
        Ok(role.unwrap_or_else(|| UserRole::Customer.to_string()))
    }

    async fn can(&self, ctx: &Context<'_>, action: String) -> Result<bool> {
        rustok_api::graphql::require_live_graphql_read(ctx, self.tenant_id).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let permission = Permission::from_str(&action).map_err(|_| {
            <async_graphql::FieldError as GraphQLError>::bad_user_input("Invalid permission action")
        })?;

        let allowed = RbacService::has_permission(db, &self.tenant_id, &self.id, &permission)
            .await
            .map_err(|error| graphql_internal_error("Unable to resolve user permission", error))?;
        rustok_api::graphql::require_live_graphql_read(ctx, self.tenant_id).await?;
        Ok(allowed)
    }

    async fn tenant_name(&self, ctx: &Context<'_>) -> Result<Option<String>> {
        if let Some((_, tenant_name)) = &self.mutation_projection {
            return Ok(tenant_name.clone());
        }
        rustok_api::graphql::require_live_graphql_read(ctx, self.tenant_id).await?;
        let loader = ctx.data::<DataLoader<TenantNameLoader>>()?;
        let name = loader.load_one(self.tenant_id).await?;
        rustok_api::graphql::require_live_graphql_read(ctx, self.tenant_id).await?;
        Ok(name)
    }

    async fn custom_fields(&self, ctx: &Context<'_>) -> Result<Option<serde_json::Value>> {
        rustok_api::graphql::require_live_graphql_read(ctx, self.tenant_id).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<crate::context::TenantContext>()?;
        let preferred_locale = ctx
            .data_opt::<RequestContext>()
            .map(|request| request.locale.as_str())
            .unwrap_or(tenant.default_locale.as_str());

        let selected = ctx
            .data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
            .and_then(|runtime| {
                runtime.shared_get::<flex_ports::SharedFlexAttachedValuesTransactionPort<
                    sea_orm::DatabaseTransaction,
                >>()
            });
        let fields = FlexAttachedValuesService::resolve_registered_generic_values_with_port(
            db,
            selected.as_deref(),
            #[cfg(feature = "mod-taxonomy")]
            None,
            self.tenant_id,
            "user",
            self.id,
            preferred_locale,
            tenant.default_locale.as_str(),
        )
        .await
        .map_err(|error| graphql_internal_error("Unable to resolve user custom fields", error))?;
        rustok_api::graphql::require_live_graphql_read(ctx, self.tenant_id).await?;
        Ok(fields)
    }
}

fn graphql_internal_error(
    message: &'static str,
    _error: impl Display,
) -> async_graphql::FieldError {
    tracing::error!(
        error_code = "graphql_user_field_failed",
        operation = message,
        "GraphQL user field failed"
    );
    <async_graphql::FieldError as GraphQLError>::internal_error(message)
}

impl From<&users::Model> for User {
    fn from(model: &users::Model) -> Self {
        Self {
            id: model.id,
            email: model.email.clone(),
            name: model.name.clone(),
            status: model.status.to_string(),
            created_at: model.created_at.to_rfc3339(),
            tenant_id: model.tenant_id,
            metadata: model.metadata.clone(),
            mutation_projection: None,
        }
    }
}

#[derive(SimpleObject, Clone)]
pub struct TenantModule {
    pub module_slug: String,
    pub enabled: bool,
    pub settings: String,
    pub revision: i64,
}

impl From<StaticTenantModuleView> for TenantModule {
    fn from(module: StaticTenantModuleView) -> Self {
        Self {
            module_slug: module.module_slug,
            enabled: module.enabled,
            settings: module.settings,
            revision: module.revision,
        }
    }
}

impl TryFrom<ModuleLifecycleStateSnapshot> for TenantModule {
    type Error = &'static str;

    fn try_from(module: ModuleLifecycleStateSnapshot) -> Result<Self, Self::Error> {
        StaticTenantModuleView::try_from(module).map(Self::from)
    }
}

/// Tenant-specific availability intent for one admitted artifact installation.
/// `expected_revision` is the only revision value accepted by the next
/// enablement command; it is one when no explicit intent has been persisted.
#[derive(SimpleObject, Clone)]
pub struct ArtifactTenantLifecycle {
    pub installation_id: Uuid,
    pub enabled: bool,
    pub revision: i64,
    pub expected_revision: i64,
}

/// Owner-issued, tenant-local intent and compare-and-set precondition.
#[derive(SimpleObject, Clone)]
pub struct ArtifactTenantIntentInventory {
    pub enabled: bool,
    pub revision: String,
    pub expected_revision: String,
}

/// Exact owner inventory row, not an observed runtime assignment.
#[derive(SimpleObject, Clone)]
pub struct ArtifactInstallationInventory {
    pub installation_id: Uuid,
    pub scope_kind: String,
    pub slug: String,
    pub version: String,
    pub manifest_digest: String,
    pub payload_digest: String,
    pub status: String,
    pub permission_registration: String,
    pub revision: String,
    pub tenant_intent: Option<ArtifactTenantIntentInventory>,
    pub capability_grant_revision: String,
    pub previous_installation_id: Option<Uuid>,
    pub rollback_prohibited: bool,
}

impl From<rustok_api::module_marketplace::ArtifactInstallationInventoryItem>
    for ArtifactInstallationInventory
{
    fn from(item: rustok_api::module_marketplace::ArtifactInstallationInventoryItem) -> Self {
        Self {
            installation_id: item.installation_id,
            scope_kind: item.scope_kind,
            slug: item.slug,
            version: item.version,
            manifest_digest: item.manifest_digest,
            payload_digest: item.payload_digest,
            status: item.status,
            permission_registration: item.permission_registration,
            revision: item.revision,
            tenant_intent: item
                .tenant_intent
                .map(|intent| ArtifactTenantIntentInventory {
                    enabled: intent.enabled,
                    revision: intent.revision,
                    expected_revision: intent.expected_revision,
                }),
            capability_grant_revision: item.capability_grant_revision,
            previous_installation_id: item.previous_installation_id,
            rollback_prohibited: item.rollback_prohibited,
        }
    }
}

/// Owner-issued activation receipt for an installation in the authenticated
/// tenant scope. The predecessor is the exact direct serving predecessor, not
/// an arbitrary historical installation.
#[derive(SimpleObject, Clone)]
pub struct ArtifactActivation {
    pub installation_id: Uuid,
    pub operation_id: Uuid,
    pub predecessor_installation_id: Option<Uuid>,
    pub installation_revision: i64,
    pub predecessor_revision: Option<i64>,
}

/// Receipt of a governed automatic transition that reached `Observing` in
/// the authenticated tenant scope. The checkpoint stays an owner record
/// until explicit finalization; `resumed` marks that this call continued a
/// previously staged transition instead of starting a new one.
#[derive(SimpleObject, Clone)]
pub struct GovernedArtifactTransition {
    pub operation_id: Uuid,
    pub checkpoint_revision: i64,
    pub installation_id: Uuid,
    pub installation_revision: i64,
    pub predecessor_installation_id: Option<Uuid>,
    pub predecessor_revision: Option<i64>,
    pub readiness_receipt_ids: Vec<Uuid>,
    pub resumed: bool,
}

/// Owner-issued deactivation receipt for an installation in the authenticated
/// tenant scope. It removes runtime bindings without deleting evidence or data.
#[derive(SimpleObject, Clone)]
pub struct ArtifactDeactivation {
    pub installation_id: Uuid,
    pub operation_id: Uuid,
    pub revision: i64,
}

/// Owner-issued uninstall receipt for an inactive installation in the
/// authenticated tenant scope. Physical retention and collection are separate.
#[derive(SimpleObject, Clone)]
pub struct ArtifactUninstall {
    pub installation_id: Uuid,
    pub operation_id: Uuid,
    pub revision: i64,
}

/// Owner-issued direct-predecessor rollback receipt in the authenticated tenant
/// scope. The returned target is the newly selected serving installation.
#[derive(SimpleObject, Clone)]
pub struct ArtifactRollback {
    pub operation_id: Uuid,
    pub source_installation_id: Uuid,
    pub target_installation_id: Uuid,
    pub source_revision: i64,
    pub target_revision: i64,
}

impl From<ArtifactRollback> for rustok_api::ArtifactRollbackView {
    fn from(r: ArtifactRollback) -> Self {
        Self {
            operation_id: r.operation_id.to_string(),
            source_installation_id: r.source_installation_id.to_string(),
            target_installation_id: r.target_installation_id.to_string(),
            source_revision: r.source_revision,
            target_revision: r.target_revision,
        }
    }
}

/// Preview evidence for an artifact settings purge.
#[derive(SimpleObject, Clone)]
pub struct ArtifactSettingsPurgePreview {
    pub installation_id: Uuid,
    pub data_owner_id: Uuid,
    pub settings_instance_id: Uuid,
    pub settings_revision: i64,
    pub has_recovery_point: bool,
    pub recovery_point_id: Option<Uuid>,
    pub can_purge: bool,
    pub reason: String,
}

/// Owner-issued receipt for a completed settings purge.
#[derive(SimpleObject, Clone)]
pub struct ArtifactSettingsPurgeReceipt {
    pub purge_operation_id: Uuid,
    pub recovery_point_id: Uuid,
    pub tombstone_revision: i64,
}

/// Preview evidence for an artifact structured data purge.
#[derive(SimpleObject, Clone)]
pub struct ArtifactDataPurgePreview {
    pub installation_id: Uuid,
    pub namespace_revision: i64,
    pub records_to_purge: i64,
    pub can_purge: bool,
    pub reason: String,
}

/// Owner-issued receipt for a completed structured data purge.
#[derive(SimpleObject, Clone)]
pub struct ArtifactDataPurgeReceipt {
    pub namespace_revision: i64,
    pub purged_records: i64,
}

/// Owner-issued receipt for a protected artifact settings recovery point.
#[derive(SimpleObject, Clone)]
pub struct ArtifactSettingsRecoveryPointReceipt {
    pub recovery_point_id: Uuid,
    pub settings_instance_id: Uuid,
    pub settings_revision: i64,
    pub retain_until: String,
}

/// Owner-issued receipt for restoring settings from a recovery point.
#[derive(SimpleObject, Clone)]
pub struct ArtifactSettingsRestoreReceipt {
    pub restore_operation_id: Uuid,
    pub recovery_point_id: Uuid,
    pub new_settings_instance_id: Uuid,
    pub target_installation_id: Option<Uuid>,
}

/// GraphQL adapter over the canonical host-safe artifact UI projection. The
/// content remains its exact tagged JSON contract because its shape is chosen
/// by the admitted contribution surface, not by a guest-provided GraphQL type.
#[derive(SimpleObject, Clone)]
pub struct ArtifactUiContribution {
    pub id: String,
    pub surface: ArtifactUiSurface,
    pub content: Json<ArtifactUiContributionViewContent>,
}

/// Typed GraphQL representation of the canonical host presentation surface.
#[derive(Enum, Copy, Clone, Debug, Eq, PartialEq)]
#[graphql(rename_items = "SCREAMING_SNAKE_CASE")]
pub enum ArtifactUiSurface {
    AdminSettings,
    AdminActions,
    AdminStatus,
    AdminHelp,
    AdminNavigation,
    AdminTable,
    AdminForm,
    StorefrontSlot,
}

impl From<ArtifactUiSurfaceContract> for ArtifactUiSurface {
    fn from(surface: ArtifactUiSurfaceContract) -> Self {
        match surface {
            ArtifactUiSurfaceContract::AdminSettings => Self::AdminSettings,
            ArtifactUiSurfaceContract::AdminActions => Self::AdminActions,
            ArtifactUiSurfaceContract::AdminStatus => Self::AdminStatus,
            ArtifactUiSurfaceContract::AdminHelp => Self::AdminHelp,
            ArtifactUiSurfaceContract::AdminNavigation => Self::AdminNavigation,
            ArtifactUiSurfaceContract::AdminTable => Self::AdminTable,
            ArtifactUiSurfaceContract::AdminForm => Self::AdminForm,
            ArtifactUiSurfaceContract::StorefrontSlot => Self::StorefrontSlot,
        }
    }
}

impl From<ArtifactUiContributionView> for ArtifactUiContribution {
    fn from(view: ArtifactUiContributionView) -> Self {
        Self {
            id: view.id,
            surface: view.surface.into(),
            content: Json(view.content),
        }
    }
}

/// GraphQL adapter over one canonical redacted artifact-binding audit entry.
/// The owner has already selected and authorized the binding through its
/// declared UI contribution before this value is constructed.
#[derive(SimpleObject, Clone)]
pub struct ArtifactUiActionAudit {
    pub execution_id: Uuid,
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub duration_ms: Option<u64>,
    pub error_code: Option<String>,
}

impl From<ArtifactBindingExecutionAuditEntry> for ArtifactUiActionAudit {
    fn from(entry: ArtifactBindingExecutionAuditEntry) -> Self {
        Self {
            execution_id: entry.execution_id,
            status: entry.status,
            started_at: entry.started_at,
            finished_at: entry.finished_at,
            duration_ms: entry.duration_ms,
            error_code: entry.error_code,
        }
    }
}

#[derive(SimpleObject, Clone)]
pub struct ModuleOperationRecoveryPlan {
    pub operation_id: Uuid,
    pub tenant_id: Uuid,
    pub module_slug: String,
    pub requested_enabled: bool,
    pub previous_effective_enabled: bool,
    pub status: String,
    pub issue: String,
    pub retryable: bool,
    pub recommended_action: String,
    pub correlation_id: Option<String>,
    pub requested_by: Option<String>,
    pub error_message: Option<String>,
}

fn sanitized_recovery_error_message(issue: &str, error_message: Option<String>) -> Option<String> {
    let _ = error_message?;

    Some(match issue {
        "post_hook_failed" => "Module lifecycle hook failed".to_string(),
        "pre_hook_failed" => "Module lifecycle operation failed before commit".to_string(),
        "other_failed" => "Module lifecycle operation failed".to_string(),
        _ => "Module lifecycle operation failed".to_string(),
    })
}

fn invalid_recovery_identity(field: &'static str) -> async_graphql::FieldError {
    tracing::error!(
        field,
        "GraphQL module recovery projection contains an invalid identity"
    );
    <async_graphql::FieldError as GraphQLError>::internal_error(
        "Module operation recovery is unavailable",
    )
}

impl TryFrom<rustok_api::ModuleOperationRecoveryPlanView> for ModuleOperationRecoveryPlan {
    type Error = async_graphql::FieldError;

    fn try_from(
        plan: rustok_api::ModuleOperationRecoveryPlanView,
    ) -> std::result::Result<Self, Self::Error> {
        let operation_id = Uuid::parse_str(&plan.operation_id)
            .map_err(|_| invalid_recovery_identity("operation_id"))?;
        let tenant_id =
            Uuid::parse_str(&plan.tenant_id).map_err(|_| invalid_recovery_identity("tenant_id"))?;
        let error_message = sanitized_recovery_error_message(&plan.issue, plan.error_message);
        Ok(Self {
            operation_id,
            tenant_id,
            module_slug: plan.module_slug,
            requested_enabled: plan.requested_enabled,
            previous_effective_enabled: plan.previous_effective_enabled,
            status: plan.status,
            issue: plan.issue,
            retryable: plan.retryable,
            recommended_action: plan.recommended_action,
            correlation_id: plan.correlation_id,
            requested_by: plan.requested_by,
            error_message,
        })
    }
}

#[derive(SimpleObject, Clone)]
pub struct InstalledModule {
    pub slug: String,
    pub source: String,
    pub crate_name: String,
    pub version: Option<String>,
    pub required: bool,
    pub dependencies: Vec<String>,
}

/// Minimal immutable composition version exposed to control-plane clients for
/// mandatory optimistic-concurrency inputs. The manifest remains owner-owned
/// and is deliberately not duplicated on this transport object.
#[derive(SimpleObject, Clone)]
pub struct ModuleCompositionSnapshot {
    pub revision: i64,
}

impl From<ModuleCompositionSnapshotView> for ModuleCompositionSnapshot {
    fn from(snapshot: ModuleCompositionSnapshotView) -> Self {
        Self {
            revision: snapshot.revision,
        }
    }
}

#[derive(SimpleObject)]
pub struct ModuleDeployment {
    pub composition_revision: i64,
    pub host_mode: Option<String>,
    pub host_profile: Option<String>,
    pub configured_profile: String,
    pub embedded_admin: Option<bool>,
    pub embedded_storefront: Option<bool>,
    pub admin: ModuleDeploymentSurface,
    pub storefronts: Vec<ModuleDeploymentSurface>,
}

#[derive(SimpleObject)]
pub struct ModuleDeploymentSurface {
    pub id: String,
    pub stack: Option<String>,
    pub public_origin: Option<String>,
    pub configured_standalone: bool,
}

impl From<ModuleDeploymentSurfaceView> for ModuleDeploymentSurface {
    fn from(surface: ModuleDeploymentSurfaceView) -> Self {
        Self {
            id: surface.id,
            stack: surface.stack,
            public_origin: surface.public_origin,
            configured_standalone: surface.configured_standalone,
        }
    }
}

impl From<ModuleDeploymentView> for ModuleDeployment {
    fn from(view: ModuleDeploymentView) -> Self {
        Self {
            composition_revision: view.composition_revision,
            host_mode: view.host_mode,
            host_profile: view.host_profile,
            configured_profile: view.configured_profile,
            embedded_admin: view.embedded_admin,
            embedded_storefront: view.embedded_storefront,
            admin: view.admin.into(),
            storefronts: view.storefronts.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(async_graphql::Enum, Copy, Clone, PartialEq, Eq)]
pub enum ModuleDependencyAction {
    Install,
    Uninstall,
}

/// Dependency impact for one native composition revision. No cascade is requested.
#[derive(SimpleObject)]
pub struct ModuleDependencyPreview {
    pub revision: i64,
    pub missing_dependencies: Vec<String>,
    pub blocking_dependents: Vec<String>,
    pub retained_dependencies: Vec<String>,
    pub blocked_reason: Option<String>,
}

macro_rules! module_inventory_page_type {
    ($name:ident, $row:ty, $owner:ty) => {
        #[derive(SimpleObject)]
        pub struct $name {
            pub rows: Vec<$row>,
            pub snapshot: String,
            pub total_count: u32,
        }

        impl From<rustok_api::module_registry_contract::ModuleInventoryPage<$owner>> for $name {
            fn from(
                page: rustok_api::module_registry_contract::ModuleInventoryPage<$owner>,
            ) -> Self {
                Self {
                    rows: page.rows.into_iter().map(Into::into).collect(),
                    snapshot: page.snapshot,
                    total_count: page.total_count,
                }
            }
        }
    };
}

module_inventory_page_type!(
    ModuleRegistryPage,
    ModuleRegistryItem,
    rustok_api::StaticModuleRegistryView
);
module_inventory_page_type!(
    InstalledModulePage,
    InstalledModule,
    rustok_api::StaticInstalledModuleView
);
module_inventory_page_type!(
    TenantModulePage,
    TenantModule,
    rustok_api::StaticTenantModuleView
);

/// A bounded batch of enabled identities from one tenant navigation snapshot.
#[derive(async_graphql::SimpleObject)]
pub struct ModuleNavigationPage {
    pub enabled_slugs: Vec<String>,
    pub snapshot: String,
    pub page_info: rustok_api::graphql::PageInfo,
}

/// GraphQL transport projection of the owner-issued module availability
/// decision. The full policy evidence remains inside the modules owner.
#[derive(SimpleObject, Clone)]
#[graphql(name = "ModuleEffectivePolicy")]
pub struct ModuleEffectivePolicyGql {
    pub policy_revision: String,
    pub decisions: Vec<ModuleEffectivePolicyDecisionGql>,
}

impl From<ModuleEffectivePolicyView> for ModuleEffectivePolicyGql {
    fn from(policy: ModuleEffectivePolicyView) -> Self {
        Self {
            policy_revision: policy.policy_revision,
            decisions: policy.decisions.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(SimpleObject, Clone)]
#[graphql(name = "ModuleEffectivePolicyDecision")]
pub struct ModuleEffectivePolicyDecisionGql {
    pub module_slug: String,
    pub enabled: bool,
    pub policy_revision: String,
    pub denial_reasons: Vec<ModuleEffectivePolicyDenialReasonGql>,
}

impl From<ModuleEffectivePolicyDecisionView> for ModuleEffectivePolicyDecisionGql {
    fn from(decision: ModuleEffectivePolicyDecisionView) -> Self {
        Self {
            module_slug: decision.module_slug,
            enabled: decision.enabled,
            policy_revision: decision.policy_revision,
            denial_reasons: decision
                .denial_reasons
                .into_iter()
                .map(Into::into)
                .collect(),
        }
    }
}

#[derive(SimpleObject, Clone)]
#[graphql(name = "ModuleEffectivePolicyDenialReason")]
pub struct ModuleEffectivePolicyDenialReasonGql {
    pub kind: String,
    pub module_slug: Option<String>,
}

impl From<ModuleEffectivePolicyDenialReasonView> for ModuleEffectivePolicyDenialReasonGql {
    fn from(reason: ModuleEffectivePolicyDenialReasonView) -> Self {
        let kind = reason.code().to_string();
        let module_slug = reason.related_module_slug().map(str::to_owned);

        Self { kind, module_slug }
    }
}

impl From<StaticInstalledModuleView> for InstalledModule {
    fn from(module: StaticInstalledModuleView) -> Self {
        Self {
            slug: module.slug,
            source: module.source,
            crate_name: module.crate_name,
            version: module.version,
            required: module.required,
            dependencies: module.dependencies,
        }
    }
}

#[derive(SimpleObject, Clone)]
pub struct MarketplaceModuleVersion {
    pub version: String,
    pub changelog: Option<String>,
    pub yanked: bool,
    pub published_at: Option<String>,
    pub checksum_sha256: Option<String>,
    pub signature_present: bool,
}

#[derive(SimpleObject, Clone)]
pub struct RegistryPublishRequestLifecycle {
    pub id: String,
    pub revision: i64,
    pub status: String,
    pub requested_by: String,
    pub publisher: Option<String>,
    pub approved_by: Option<String>,
    pub rejected_by: Option<String>,
    pub rejection_reason: Option<String>,
    pub changes_requested_by: Option<String>,
    pub changes_requested_reason: Option<String>,
    pub changes_requested_reason_code: Option<String>,
    pub changes_requested_at: Option<String>,
    pub held_by: Option<String>,
    pub held_reason: Option<String>,
    pub held_reason_code: Option<String>,
    pub held_at: Option<String>,
    pub held_from_status: Option<String>,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    pub published_at: Option<String>,
}

#[derive(SimpleObject, Clone)]
pub struct RegistryReleaseLifecycle {
    pub revision: i64,
    pub version: String,
    pub status: String,
    pub publisher: String,
    pub checksum_sha256: Option<String>,
    pub published_at: String,
    pub yanked_reason: Option<String>,
    pub yanked_by: Option<String>,
    pub yanked_at: Option<String>,
}

#[derive(SimpleObject, Clone)]
pub struct RegistryOwnerLifecycle {
    pub revision: i64,
    pub owner: String,
    pub bound_by: String,
    pub bound_at: String,
    pub updated_at: String,
}

#[derive(SimpleObject, Clone)]
pub struct RegistryOwnerTransitionLifecycle {
    pub previous_owner: Option<String>,
    pub new_owner: Option<String>,
    pub bound_by: Option<String>,
}

#[derive(SimpleObject, Clone)]
pub struct RegistryAutomatedCheckLifecycle {
    pub key: String,
    pub status: String,
    pub detail: Option<String>,
}

#[derive(SimpleObject, Clone)]
pub struct RegistryGovernanceEventPayloadLifecycle {
    pub reason: Option<String>,
    pub reason_code: Option<String>,
    pub detail: Option<String>,
    pub version: Option<String>,
    pub stage_key: Option<String>,
    pub attempt_number: Option<i32>,
    pub owner_transition: Option<RegistryOwnerTransitionLifecycle>,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    pub mode: Option<String>,
    pub automated_checks: Vec<RegistryAutomatedCheckLifecycle>,
}

#[derive(SimpleObject, Clone)]
pub struct RegistryGovernanceEventLifecycle {
    pub id: String,
    pub event_type: String,
    pub actor: String,
    pub publisher: Option<String>,
    pub payload: RegistryGovernanceEventPayloadLifecycle,
    pub created_at: String,
}

#[derive(SimpleObject, Clone)]
pub struct RegistryFollowUpGateLifecycle {
    pub key: String,
    pub status: String,
    pub detail: String,
    pub updated_at: String,
}

#[derive(SimpleObject, Clone)]
pub struct RegistryValidationStageLifecycle {
    pub key: String,
    pub status: String,
    pub detail: String,
    pub attempt_number: i32,
    pub updated_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub execution_mode: String,
    pub runnable: bool,
    pub requires_manual_confirmation: bool,
    pub allowed_terminal_reason_codes: Vec<String>,
    pub suggested_pass_reason_code: Option<String>,
    pub suggested_failure_reason_code: Option<String>,
    pub suggested_blocked_reason_code: Option<String>,
}

#[derive(SimpleObject, Clone)]
pub struct RegistryModerationPolicyLifecycle {
    pub mode: String,
    pub live_publish_supported: bool,
    pub live_governance_supported: bool,
    pub manual_review_required: bool,
    pub restriction_reason_code: Option<String>,
    pub restriction_reason: String,
}

#[derive(SimpleObject, Clone)]
pub struct RegistryGovernanceActionLifecycle {
    pub key: String,
    pub reason_required: bool,
    pub reason_code_required: bool,
    pub reason_codes: Vec<String>,
    pub destructive: bool,
}

#[derive(SimpleObject, Clone)]
pub struct RegistryModuleLifecycle {
    pub moderation_policy: RegistryModerationPolicyLifecycle,
    pub owner_binding: Option<RegistryOwnerLifecycle>,
    pub latest_request: Option<RegistryPublishRequestLifecycle>,
    pub latest_release: Option<RegistryReleaseLifecycle>,
    pub recent_events: Vec<RegistryGovernanceEventLifecycle>,
    pub follow_up_gates: Vec<RegistryFollowUpGateLifecycle>,
    pub validation_stages: Vec<RegistryValidationStageLifecycle>,
    pub governance_actions: Vec<RegistryGovernanceActionLifecycle>,
}

#[derive(SimpleObject, Clone)]
pub struct ModuleSettingField {
    pub key: String,
    pub required_modules: Vec<String>,
    #[graphql(name = "type")]
    pub value_type: String,
    pub required: bool,
    pub default_value: Option<serde_json::Value>,
    pub description: Option<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub options: Vec<serde_json::Value>,
    pub object_keys: Vec<String>,
    pub item_type: Option<String>,
    pub shape: Option<serde_json::Value>,
}

#[derive(SimpleObject, Clone)]
pub struct MarketplaceModule {
    pub slug: String,
    pub name: String,
    pub latest_version: String,
    pub description: String,
    pub source: String,
    pub kind: String,
    pub category: String,
    pub tags: Vec<String>,
    pub icon_url: Option<String>,
    pub banner_url: Option<String>,
    pub screenshots: Vec<String>,
    pub crate_name: String,
    pub dependencies: Vec<String>,
    pub ownership: String,
    pub trust_level: String,
    pub rustok_min_version: Option<String>,
    pub rustok_max_version: Option<String>,
    pub publisher: Option<String>,
    pub checksum_sha256: Option<String>,
    pub signature_present: bool,
    pub versions: Vec<MarketplaceModuleVersion>,
    pub has_admin_ui: bool,
    pub has_storefront_ui: bool,
    pub ui_classification: String,
    pub registry_lifecycle: Option<RegistryModuleLifecycle>,
    pub compatible: bool,
    pub recommended_admin_surfaces: Vec<String>,
    pub showcase_admin_surfaces: Vec<String>,
    pub settings_schema: Vec<ModuleSettingField>,
    pub installed: bool,
    pub installed_version: Option<String>,
    pub update_available: bool,
}

impl From<rustok_api::MarketplaceModuleVersion> for MarketplaceModuleVersion {
    fn from(value: rustok_api::MarketplaceModuleVersion) -> Self {
        Self {
            version: value.version,
            changelog: value.changelog,
            yanked: value.yanked,
            published_at: value.published_at,
            checksum_sha256: value.checksum_sha256,
            signature_present: value.signature_present,
        }
    }
}

impl From<rustok_api::RegistryOwnerTransitionLifecycle> for RegistryOwnerTransitionLifecycle {
    fn from(value: rustok_api::RegistryOwnerTransitionLifecycle) -> Self {
        Self {
            previous_owner: value.previous_owner,
            new_owner: value.new_owner,
            bound_by: value.bound_by,
        }
    }
}

impl From<rustok_api::RegistryAutomatedCheckLifecycle> for RegistryAutomatedCheckLifecycle {
    fn from(value: rustok_api::RegistryAutomatedCheckLifecycle) -> Self {
        Self {
            key: value.key,
            status: value.status,
            detail: value.detail,
        }
    }
}

impl From<rustok_api::RegistryGovernanceEventPayloadLifecycle>
    for RegistryGovernanceEventPayloadLifecycle
{
    fn from(value: rustok_api::RegistryGovernanceEventPayloadLifecycle) -> Self {
        Self {
            reason: value.reason,
            reason_code: value.reason_code,
            detail: value.detail,
            version: value.version,
            stage_key: value.stage_key,
            attempt_number: value.attempt_number,
            owner_transition: value.owner_transition.map(Into::into),
            warnings: value.warnings,
            errors: value.errors,
            mode: value.mode,
            automated_checks: value.automated_checks.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<rustok_api::RegistryGovernanceEventLifecycle> for RegistryGovernanceEventLifecycle {
    fn from(value: rustok_api::RegistryGovernanceEventLifecycle) -> Self {
        Self {
            id: value.id,
            event_type: value.event_type,
            actor: value.actor,
            publisher: value.publisher,
            payload: value.payload.into(),
            created_at: value.created_at,
        }
    }
}

impl From<rustok_api::RegistryFollowUpGateLifecycle> for RegistryFollowUpGateLifecycle {
    fn from(value: rustok_api::RegistryFollowUpGateLifecycle) -> Self {
        Self {
            key: value.key,
            status: value.status,
            detail: value.detail,
            updated_at: value.updated_at,
        }
    }
}

impl From<rustok_api::RegistryValidationStageLifecycle> for RegistryValidationStageLifecycle {
    fn from(value: rustok_api::RegistryValidationStageLifecycle) -> Self {
        Self {
            key: value.key,
            status: value.status,
            detail: value.detail,
            attempt_number: value.attempt_number,
            updated_at: value.updated_at,
            started_at: value.started_at,
            finished_at: value.finished_at,
            execution_mode: value.execution_mode,
            runnable: value.runnable,
            requires_manual_confirmation: value.requires_manual_confirmation,
            allowed_terminal_reason_codes: value.allowed_terminal_reason_codes,
            suggested_pass_reason_code: value.suggested_pass_reason_code,
            suggested_failure_reason_code: value.suggested_failure_reason_code,
            suggested_blocked_reason_code: value.suggested_blocked_reason_code,
        }
    }
}

impl From<rustok_api::RegistryGovernanceActionLifecycle> for RegistryGovernanceActionLifecycle {
    fn from(value: rustok_api::RegistryGovernanceActionLifecycle) -> Self {
        Self {
            key: value.key,
            reason_required: value.reason_required,
            reason_code_required: value.reason_code_required,
            reason_codes: value.reason_codes,
            destructive: value.destructive,
        }
    }
}

impl From<rustok_api::RegistryModerationPolicyLifecycle> for RegistryModerationPolicyLifecycle {
    fn from(value: rustok_api::RegistryModerationPolicyLifecycle) -> Self {
        Self {
            mode: value.mode,
            live_publish_supported: value.live_publish_supported,
            live_governance_supported: value.live_governance_supported,
            manual_review_required: value.manual_review_required,
            restriction_reason_code: value.restriction_reason_code,
            restriction_reason: value.restriction_reason,
        }
    }
}

impl From<rustok_api::RegistryOwnerLifecycle> for RegistryOwnerLifecycle {
    fn from(value: rustok_api::RegistryOwnerLifecycle) -> Self {
        Self {
            revision: value.revision,
            owner: value.owner,
            bound_by: value.bound_by,
            bound_at: value.bound_at,
            updated_at: value.updated_at,
        }
    }
}

impl From<rustok_api::RegistryPublishRequestLifecycle> for RegistryPublishRequestLifecycle {
    fn from(value: rustok_api::RegistryPublishRequestLifecycle) -> Self {
        Self {
            id: value.id,
            revision: value.revision,
            status: value.status,
            requested_by: value.requested_by,
            publisher: value.publisher,
            approved_by: value.approved_by,
            rejected_by: value.rejected_by,
            rejection_reason: value.rejection_reason,
            changes_requested_by: value.changes_requested_by,
            changes_requested_reason: value.changes_requested_reason,
            changes_requested_reason_code: value.changes_requested_reason_code,
            changes_requested_at: value.changes_requested_at,
            held_by: value.held_by,
            held_reason: value.held_reason,
            held_reason_code: value.held_reason_code,
            held_at: value.held_at,
            held_from_status: value.held_from_status,
            warnings: value.warnings,
            errors: value.errors,
            created_at: value.created_at,
            updated_at: value.updated_at,
            published_at: value.published_at,
        }
    }
}

impl From<rustok_api::RegistryReleaseLifecycle> for RegistryReleaseLifecycle {
    fn from(value: rustok_api::RegistryReleaseLifecycle) -> Self {
        Self {
            revision: value.revision,
            version: value.version,
            status: value.status,
            publisher: value.publisher,
            checksum_sha256: value.checksum_sha256,
            published_at: value.published_at,
            yanked_reason: value.yanked_reason,
            yanked_by: value.yanked_by,
            yanked_at: value.yanked_at,
        }
    }
}

impl From<rustok_api::RegistryModuleLifecycle> for RegistryModuleLifecycle {
    fn from(value: rustok_api::RegistryModuleLifecycle) -> Self {
        Self {
            moderation_policy: value.moderation_policy.into(),
            owner_binding: value.owner_binding.map(Into::into),
            latest_request: value.latest_request.map(Into::into),
            latest_release: value.latest_release.map(Into::into),
            recent_events: value.recent_events.into_iter().map(Into::into).collect(),
            follow_up_gates: value.follow_up_gates.into_iter().map(Into::into).collect(),
            validation_stages: value
                .validation_stages
                .into_iter()
                .map(Into::into)
                .collect(),
            governance_actions: value
                .governance_actions
                .into_iter()
                .map(Into::into)
                .collect(),
        }
    }
}

impl From<rustok_api::ModuleSettingField> for ModuleSettingField {
    fn from(value: rustok_api::ModuleSettingField) -> Self {
        Self {
            key: value.key,
            required_modules: value.required_modules,
            value_type: value.value_type,
            required: value.required,
            default_value: value.default_value,
            description: value.description,
            min: value.min,
            max: value.max,
            options: value.options,
            object_keys: value.object_keys,
            item_type: value.item_type,
            shape: value.shape,
        }
    }
}

impl From<rustok_api::MarketplaceModule> for MarketplaceModule {
    fn from(value: rustok_api::MarketplaceModule) -> Self {
        Self {
            slug: value.slug,
            name: value.name,
            latest_version: value.latest_version,
            description: value.description,
            source: value.source,
            kind: value.kind,
            category: value.category,
            tags: value.tags,
            icon_url: value.icon_url,
            banner_url: value.banner_url,
            screenshots: value.screenshots,
            crate_name: value.crate_name,
            dependencies: value.dependencies,
            ownership: value.ownership,
            trust_level: value.trust_level,
            rustok_min_version: value.rustok_min_version,
            rustok_max_version: value.rustok_max_version,
            publisher: value.publisher,
            checksum_sha256: value.checksum_sha256,
            signature_present: value.signature_present,
            versions: value.versions.into_iter().map(Into::into).collect(),
            has_admin_ui: value.has_admin_ui,
            has_storefront_ui: value.has_storefront_ui,
            ui_classification: value.ui_classification,
            registry_lifecycle: value.registry_lifecycle.map(Into::into),
            compatible: value.compatible,
            recommended_admin_surfaces: value.recommended_admin_surfaces,
            showcase_admin_surfaces: value.showcase_admin_surfaces,
            settings_schema: value.settings_schema.into_iter().map(Into::into).collect(),
            installed: value.installed,
            installed_version: value.installed_version,
            update_available: value.update_available,
        }
    }
}

#[derive(Enum, Copy, Clone, Debug, Eq, PartialEq)]
#[graphql(rename_items = "SCREAMING_SNAKE_CASE")]
pub enum MarketplaceRegistryStatus {
    Unknown,
    Ready,
    Degraded,
}

#[derive(SimpleObject, Clone, Debug, Eq, PartialEq)]
pub struct MarketplaceRegistryFreshness {
    pub registry_id: String,
    pub status: MarketplaceRegistryStatus,
    pub last_success_unix_ms: Option<u64>,
    pub consecutive_failures: u64,
}

impl From<rustok_api::MarketplaceRegistryFreshness> for MarketplaceRegistryFreshness {
    fn from(value: rustok_api::MarketplaceRegistryFreshness) -> Self {
        Self {
            registry_id: value.registry_id,
            status: match value.status {
                rustok_api::MarketplaceRegistryStatus::Unknown => {
                    MarketplaceRegistryStatus::Unknown
                }
                rustok_api::MarketplaceRegistryStatus::Ready => MarketplaceRegistryStatus::Ready,
                rustok_api::MarketplaceRegistryStatus::Degraded => {
                    MarketplaceRegistryStatus::Degraded
                }
            },
            last_success_unix_ms: value.last_success_unix_ms,
            consecutive_failures: value.consecutive_failures,
        }
    }
}

#[derive(Enum, Copy, Clone, Debug, Eq, PartialEq)]
#[graphql(rename_items = "SCREAMING_SNAKE_CASE")]
pub enum GqlBuildStatus {
    Queued,
    Running,
    Success,
    Failed,
    Cancelled,
}

#[derive(Enum, Copy, Clone, Debug, Eq, PartialEq)]
#[graphql(rename_items = "SCREAMING_SNAKE_CASE")]
pub enum GqlBuildEventKind {
    Requested,
    Started,
    Progress,
    Completed,
    Cancelled,
    Failed,
}

impl From<BuildStatus> for GqlBuildStatus {
    fn from(status: BuildStatus) -> Self {
        match status {
            BuildStatus::Queued => Self::Queued,
            BuildStatus::Running => Self::Running,
            BuildStatus::Success => Self::Success,
            BuildStatus::Failed => Self::Failed,
            BuildStatus::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Enum, Copy, Clone, Debug, Eq, PartialEq)]
#[graphql(rename_items = "SCREAMING_SNAKE_CASE")]
pub enum GqlBuildStage {
    Pending,
    Checkout,
    Build,
    Test,
    Deploy,
    Complete,
}

impl From<BuildStage> for GqlBuildStage {
    fn from(stage: BuildStage) -> Self {
        match stage {
            BuildStage::Pending => Self::Pending,
            BuildStage::Checkout => Self::Checkout,
            BuildStage::Build => Self::Build,
            BuildStage::Test => Self::Test,
            BuildStage::Deploy => Self::Deploy,
            BuildStage::Complete => Self::Complete,
        }
    }
}

#[derive(Enum, Copy, Clone, Debug, Eq, PartialEq)]
#[graphql(rename_items = "SCREAMING_SNAKE_CASE")]
pub enum GqlDeploymentProfile {
    Monolith,
    ServerWithAdmin,
    ServerWithStorefront,
    HeadlessApi,
    Worker,
    Registry,
}

impl From<PlatformDeploymentProfile> for GqlDeploymentProfile {
    fn from(profile: PlatformDeploymentProfile) -> Self {
        match profile {
            PlatformDeploymentProfile::Monolith => Self::Monolith,
            PlatformDeploymentProfile::ServerWithAdmin => Self::ServerWithAdmin,
            PlatformDeploymentProfile::ServerWithStorefront => Self::ServerWithStorefront,
            PlatformDeploymentProfile::HeadlessApi => Self::HeadlessApi,
            PlatformDeploymentProfile::Worker => Self::Worker,
            PlatformDeploymentProfile::Registry => Self::Registry,
        }
    }
}

impl From<PlatformBuildStatus> for GqlBuildStatus {
    fn from(status: PlatformBuildStatus) -> Self {
        match status {
            PlatformBuildStatus::Queued => Self::Queued,
            PlatformBuildStatus::Running => Self::Running,
            PlatformBuildStatus::Success => Self::Success,
            PlatformBuildStatus::Failed => Self::Failed,
            PlatformBuildStatus::Cancelled => Self::Cancelled,
        }
    }
}

impl From<PlatformBuildStage> for GqlBuildStage {
    fn from(stage: PlatformBuildStage) -> Self {
        match stage {
            PlatformBuildStage::Pending => Self::Pending,
            PlatformBuildStage::Checkout => Self::Checkout,
            PlatformBuildStage::Build => Self::Build,
            PlatformBuildStage::Test => Self::Test,
            PlatformBuildStage::Deploy => Self::Deploy,
            PlatformBuildStage::Complete => Self::Complete,
        }
    }
}

#[derive(SimpleObject, Clone)]
pub struct BuildJob {
    pub id: String,
    pub status: GqlBuildStatus,
    pub stage: GqlBuildStage,
    pub progress: i32,
    pub profile: GqlDeploymentProfile,
    pub manifest_ref: String,
    pub manifest_hash: String,
    pub manifest_revision: i64,
    pub modules_delta: String,
    pub build_command: Option<String>,
    pub build_features: Vec<String>,
    pub build_target: Option<String>,
    pub build_profile: Option<String>,
    pub requested_by: String,
    pub reason: Option<String>,
    pub logs_url: Option<String>,
    pub error_message: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl BuildJob {
    pub fn from_snapshot(snapshot: &PlatformBuildSnapshot) -> Self {
        Self {
            id: snapshot.id.clone(),
            status: snapshot.status.into(),
            stage: snapshot.stage.into(),
            progress: snapshot.progress,
            profile: snapshot.profile.into(),
            manifest_ref: snapshot.manifest_ref.clone(),
            manifest_hash: snapshot.manifest_hash.clone(),
            manifest_revision: snapshot.manifest_revision,
            modules_delta: snapshot.modules_delta.clone(),
            build_command: snapshot.build_command.clone(),
            build_features: snapshot.build_features.clone(),
            build_target: snapshot.build_target.clone(),
            build_profile: snapshot.build_profile.clone(),
            requested_by: snapshot.requested_by.clone(),
            reason: snapshot.reason.clone(),
            logs_url: snapshot.logs_url.clone(),
            error_message: snapshot.error_message.clone(),
            started_at: snapshot.started_at.clone(),
            finished_at: snapshot.finished_at.clone(),
            created_at: snapshot.created_at.clone(),
            updated_at: snapshot.updated_at.clone(),
        }
    }
}

#[derive(SimpleObject, Clone)]
pub struct BuildProgressEvent {
    pub kind: GqlBuildEventKind,
    pub build_id: String,
    pub status: GqlBuildStatus,
    pub stage: GqlBuildStage,
    pub progress: i32,
    pub error_message: Option<String>,
}

impl BuildProgressEvent {
    pub fn from_event(event: BuildEvent) -> Self {
        match event {
            BuildEvent::BuildRequested { build_id, .. } => Self {
                kind: GqlBuildEventKind::Requested,
                build_id: build_id.to_string(),
                status: GqlBuildStatus::Queued,
                stage: GqlBuildStage::Pending,
                progress: 0,
                error_message: None,
            },
            BuildEvent::BuildStarted {
                build_id,
                stage,
                progress,
            } => Self {
                kind: GqlBuildEventKind::Started,
                build_id: build_id.to_string(),
                status: GqlBuildStatus::Running,
                stage: stage.into(),
                progress,
                error_message: None,
            },
            BuildEvent::BuildProgress {
                build_id,
                stage,
                progress,
            } => Self {
                kind: GqlBuildEventKind::Progress,
                build_id: build_id.to_string(),
                status: GqlBuildStatus::Running,
                stage: stage.into(),
                progress,
                error_message: None,
            },
            BuildEvent::BuildCompleted { build_id } => Self {
                kind: GqlBuildEventKind::Completed,
                build_id: build_id.to_string(),
                status: GqlBuildStatus::Success,
                stage: GqlBuildStage::Complete,
                progress: 100,
                error_message: None,
            },
            BuildEvent::BuildCancelled {
                build_id,
                stage,
                progress,
            } => Self {
                kind: GqlBuildEventKind::Cancelled,
                build_id: build_id.to_string(),
                status: GqlBuildStatus::Cancelled,
                stage: stage.into(),
                progress,
                error_message: None,
            },
            BuildEvent::BuildFailed {
                build_id,
                stage,
                progress,
                error,
            } => Self {
                kind: GqlBuildEventKind::Failed,
                build_id: build_id.to_string(),
                status: GqlBuildStatus::Failed,
                stage: stage.into(),
                progress,
                error_message: Some(error),
            },
        }
    }
}

#[derive(SimpleObject, Clone)]
pub struct DeleteUserPayload {
    pub success: bool,
}

#[derive(SimpleObject, Clone)]
pub struct ModuleRegistryItem {
    pub module_slug: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub kind: String,
    pub enabled: bool,
    pub lifecycle_revision: i64,
    pub dependencies: Vec<String>,
    pub ownership: String,
    pub trust_level: String,
    pub has_admin_ui: bool,
    pub has_storefront_ui: bool,
    pub ui_classification: String,
    pub recommended_admin_surfaces: Vec<String>,
    pub showcase_admin_surfaces: Vec<String>,
}

impl From<StaticModuleRegistryView> for ModuleRegistryItem {
    fn from(module: StaticModuleRegistryView) -> Self {
        Self {
            module_slug: module.module_slug,
            name: module.name,
            description: module.description,
            version: module.version,
            kind: module.kind,
            enabled: module.enabled,
            lifecycle_revision: module.lifecycle_revision,
            dependencies: module.dependencies,
            ownership: module.ownership,
            trust_level: module.trust_level,
            has_admin_ui: module.has_admin_ui,
            has_storefront_ui: module.has_storefront_ui,
            ui_classification: module.ui_classification,
            recommended_admin_surfaces: module.recommended_admin_surfaces,
            showcase_admin_surfaces: module.showcase_admin_surfaces,
        }
    }
}

#[derive(SimpleObject, Debug, Clone)]
pub struct UserEdge {
    pub node: User,
    pub cursor: String,
}

#[derive(SimpleObject, Debug, Clone)]
pub struct UserConnection {
    pub edges: Vec<UserEdge>,
    pub page_info: PageInfo,
}

#[derive(SimpleObject, Clone)]
pub struct DashboardStats {
    pub total_users: i64,
    pub total_posts: i64,
    pub total_orders: i64,
    pub total_revenue: i64,
    pub users_change: f64,
    pub posts_change: f64,
    pub orders_change: f64,
    pub revenue_change: f64,
}

#[derive(SimpleObject, Clone)]
pub struct ActivityItem {
    pub id: String,
    pub r#type: String,
    pub description: String,
    pub timestamp: String,
    pub user: Option<ActivityUser>,
}

#[derive(SimpleObject, Clone)]
pub struct ActivityUser {
    pub id: String,
    pub name: Option<String>,
}

#[cfg(test)]
mod tests {
    use rustok_api::{
        ArtifactUiActionConfirmation, ArtifactUiContributionView,
        ArtifactUiContributionViewContent, ArtifactUiSurface as ArtifactUiSurfaceContract,
    };

    use super::{
        ArtifactUiContribution, ArtifactUiSurface, graphql_internal_error,
        sanitized_recovery_error_message,
    };

    #[tokio::test]
    async fn fixed_site_language_options_use_only_the_admitted_languages_without_database_io() {
        use crate::graphql::queries::RootQuery;
        use crate::middleware::locale::SiteLanguageMetadata;
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use async_graphql::{EmptyMutation, EmptySubscription, Request, Schema};
        use rustok_api::{SiteLocaleAdmission, TenantContext};
        use std::sync::Arc;
        use uuid::Uuid;

        let db = sea_orm::DatabaseConnection::default();
        let tenant_id = Uuid::new_v4();
        let schema = Schema::build(RootQuery, EmptyMutation, EmptySubscription)
            .data(ServerRuntimeContext::new(db.clone(), Default::default()))
            .data(db)
            .data(TenantContext {
                id: tenant_id,
                name: "Site".into(),
                slug: "site".into(),
                domain: None,
                settings: serde_json::json!({}),
                default_locale: "en".into(),
                is_active: true,
            })
            .data(SiteLocaleAdmission::new(["fr"], "fr".into()))
            .finish();
        let request = |id| {
            Request::new("{ currentTenant { siteLanguageSelection { defaultLocale hideLocalePrefix enabledLanguages { locale name nativeName } } } }")
            .data(Arc::new(SiteLanguageMetadata {
                tenant_id: id,
                labels: [
                    ("en".to_owned(), ("English".to_owned(), "English".to_owned())),
                    ("fr".to_owned(), ("French".to_owned(), "Français".to_owned())),
                ].into(),
                hide_locale_prefix: tokio::sync::OnceCell::from(true),
            }))
        };
        let result = schema.execute(request(tenant_id)).await;
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let selection = &result.data.into_json().unwrap()["currentTenant"]["siteLanguageSelection"];
        assert_eq!(
            *selection,
            serde_json::json!({
                "defaultLocale":"fr", "hideLocalePrefix":true,
                "enabledLanguages":[{"locale":"fr","name":"French","nativeName":"Français"}]
            })
        );
        assert!(
            !schema
                .execute(request(Uuid::new_v4()))
                .await
                .errors
                .is_empty()
        );
    }

    #[tokio::test]
    async fn selected_channel_locale_graphql_uses_exact_admitted_projection() {
        use crate::graphql::queries::RootQuery;
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use async_graphql::{EmptyMutation, EmptySubscription, Request, Schema};
        use rustok_api::{
            ChannelContext, ChannelResolutionSource, RuntimeLocale, SiteLocaleAdmission,
            TenantContext,
        };
        use rustok_channel_ports::{
            ChannelLocaleConfiguration, ChannelLocalePolicy, ChannelLocaleProjection,
            SharedChannelLocalePolicyPort,
        };
        use uuid::Uuid;

        let db = sea_orm::DatabaseConnection::default();
        let tenant_id = Uuid::new_v4();
        let channel_id = Uuid::new_v4();
        let runtime = ServerRuntimeContext::new(db.clone(), Default::default());
        runtime.shared_insert::<Option<SharedChannelLocalePolicyPort>>(None);
        runtime.shared_insert::<Option<std::sync::Arc<dyn rustok_tenant_ports::TenantLocalePolicyPort>>>(None);
        let channel = ChannelContext {
            id: channel_id,
            tenant_id,
            slug: "web".into(),
            name: "Web".into(),
            is_active: true,
            status: "active".into(),
            target_type: None,
            target_value: None,
            settings: serde_json::json!({}),
            resolution_source: ChannelResolutionSource::Default,
            resolution_trace: vec![],
        };
        let schema = Schema::build(RootQuery, EmptyMutation, EmptySubscription)
            .data(runtime)
            .data(db)
            .data(channel)
            .data(TenantContext {
                id: tenant_id,
                name: "Site".into(),
                slug: "site".into(),
                domain: None,
                settings: serde_json::json!({}),
                default_locale: "fr".into(),
                is_active: true,
            })
            .data(SiteLocaleAdmission::new(["fr", "sr-Latn-RS"], "fr".into()))
            .finish();
        let tag = |raw| RuntimeLocale::new(raw).unwrap();
        let proof = ChannelLocaleProjection {
            tenant_id,
            channel_id,
            slug: "web".into(),
            is_active: true,
            configuration: ChannelLocaleConfiguration {
                revision: 7,
                policy: ChannelLocalePolicy {
                    locales: vec![tag("fr"), tag("sr-Latn-RS")],
                    default_locale: tag("fr"),
                    fallbacks: Default::default(),
                },
            },
        };
        let request = |proof| {
            Request::new("{ currentTenant { siteLanguageSelection { defaultLocale enabledLanguages { locale } } } }").data(proof)
        };
        let result = schema.execute(request(proof.clone())).await;
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(
            result.data.into_json().unwrap()["currentTenant"]["siteLanguageSelection"],
            serde_json::json!({"defaultLocale":"fr","enabledLanguages":[{"locale":"fr"},{"locale":"sr-Latn-RS"}]})
        );
        let mut foreign = proof.clone();
        foreign.channel_id = Uuid::new_v4();
        assert!(!schema.execute(request(foreign)).await.errors.is_empty());
        let mut substituted = proof;
        substituted.configuration.policy = ChannelLocalePolicy::single(tag("en"));
        assert!(!schema.execute(request(substituted)).await.errors.is_empty());
    }

    #[test]
    fn graphql_user_internal_error_redacts_backend_diagnostics() {
        let error = graphql_internal_error(
            "Unable to resolve user role",
            "database password=secret table=user_roles query=SELECT * FROM user_roles",
        );

        assert_eq!(error.message, "Unable to resolve user role");
        assert!(!error.message.contains("database password=secret"));
        assert_eq!(
            error
                .extensions
                .as_ref()
                .and_then(|extensions| extensions.get("code"))
                .cloned()
                .and_then(|value| value.into_json().ok())
                .and_then(|value| value.as_str().map(ToOwned::to_owned))
                .as_deref(),
            Some("INTERNAL_ERROR")
        );
    }

    #[test]
    fn recovery_error_message_redacts_owner_diagnostics() {
        let redacted = sanitized_recovery_error_message(
            "post_hook_failed",
            Some("post-hook: database password=secret table=module_operations".to_string()),
        );

        assert_eq!(redacted.as_deref(), Some("Module lifecycle hook failed"));
    }

    fn recovery_view() -> rustok_api::ModuleOperationRecoveryPlanView {
        rustok_api::ModuleOperationRecoveryPlanView {
            operation_id: "11111111-1111-1111-1111-111111111111".to_string(),
            tenant_id: "22222222-2222-2222-2222-222222222222".to_string(),
            module_slug: "forum".to_string(),
            requested_enabled: true,
            previous_effective_enabled: false,
            status: "committed_hook_failed".to_string(),
            issue: "post_hook_failed".to_string(),
            retryable: true,
            recommended_action: "retry_post_hook".to_string(),
            correlation_id: Some("correlation".to_string()),
            requested_by: Some("operator".to_string()),
            error_message: Some("hook failure: secret backend diagnostic".to_string()),
        }
    }

    #[test]
    fn recovery_plan_projection_preserves_facts_and_redacts_diagnostics() {
        let view = recovery_view();
        let plan = super::ModuleOperationRecoveryPlan::try_from(view.clone())
            .expect("valid identities should project");
        assert_eq!(plan.operation_id.to_string(), view.operation_id);
        assert_eq!(plan.tenant_id.to_string(), view.tenant_id);
        assert_eq!(plan.module_slug, view.module_slug);
        assert_eq!(plan.requested_enabled, view.requested_enabled);
        assert_eq!(
            plan.previous_effective_enabled,
            view.previous_effective_enabled
        );
        assert_eq!(plan.status, view.status);
        assert_eq!(plan.issue, view.issue);
        assert_eq!(plan.retryable, view.retryable);
        assert_eq!(plan.recommended_action, view.recommended_action);
        assert_eq!(plan.correlation_id, view.correlation_id);
        assert_eq!(plan.requested_by, view.requested_by);
        assert_eq!(
            plan.error_message.as_deref(),
            Some("Module lifecycle hook failed")
        );

        let mut no_error = recovery_view();
        no_error.error_message = None;
        assert!(
            super::ModuleOperationRecoveryPlan::try_from(no_error)
                .expect("valid identities should project")
                .error_message
                .is_none()
        );
    }

    struct RecoveryProjectionQuery {
        views: Vec<rustok_api::ModuleOperationRecoveryPlanView>,
    }

    #[async_graphql::Object]
    impl RecoveryProjectionQuery {
        async fn recovery_plan(&self) -> async_graphql::Result<super::ModuleOperationRecoveryPlan> {
            super::ModuleOperationRecoveryPlan::try_from(self.views[0].clone())
        }

        async fn recovery_plans(
            &self,
        ) -> async_graphql::Result<Vec<super::ModuleOperationRecoveryPlan>> {
            self.views
                .iter()
                .cloned()
                .map(super::ModuleOperationRecoveryPlan::try_from)
                .collect()
        }
    }

    #[tokio::test]
    async fn invalid_recovery_identities_return_safe_graphql_errors() {
        for invalid_field in ["operation_id", "tenant_id"] {
            let mut view = recovery_view();
            let secret = "invalid-uuid-secret";
            if invalid_field == "operation_id" {
                view.operation_id = secret.to_string();
            } else {
                view.tenant_id = secret.to_string();
            }
            let schema = async_graphql::Schema::build(
                RecoveryProjectionQuery {
                    views: vec![recovery_view(), view],
                },
                async_graphql::EmptyMutation,
                async_graphql::EmptySubscription,
            )
            .finish();
            // The second, malformed entry must fail the whole list, not be silently dropped.
            let response = schema
                .execute("{ recoveryPlans { operationId tenantId } }")
                .await;
            assert_eq!(response.errors.len(), 1);
            let error = &response.errors[0];
            assert_eq!(error.message, "Module operation recovery is unavailable");
            assert!(!error.message.contains(secret));
            assert_eq!(
                error.extensions.as_ref().and_then(|e| e.get("code")),
                Some(&async_graphql::Value::from("INTERNAL_ERROR"))
            );
            assert_eq!(response.data, async_graphql::Value::Null);
        }
    }

    #[tokio::test]
    async fn single_invalid_recovery_plan_returns_safe_graphql_error() {
        let mut view = recovery_view();
        view.operation_id = "invalid-single-secret".to_string();
        let schema = async_graphql::Schema::build(
            RecoveryProjectionQuery { views: vec![view] },
            async_graphql::EmptyMutation,
            async_graphql::EmptySubscription,
        )
        .finish();
        let response = schema.execute("{ recoveryPlan { operationId } }").await;
        assert_eq!(response.errors.len(), 1);
        assert_eq!(
            response.errors[0].message,
            "Module operation recovery is unavailable"
        );
        assert!(!response.errors[0].message.contains("invalid-single-secret"));
        assert_eq!(response.data, async_graphql::Value::Null);
    }

    #[test]
    fn artifact_ui_adapter_preserves_the_canonical_projection() {
        let view = ArtifactUiContributionView {
            id: "profile_form".to_string(),
            surface: ArtifactUiSurfaceContract::AdminForm,
            content: ArtifactUiContributionViewContent::Form {
                title: "Profile".to_string(),
                schema: serde_json::json!({"type": "object"}),
                confirmation: ArtifactUiActionConfirmation::Acknowledge,
                destructive: false,
            },
        };

        let contribution = ArtifactUiContribution::from(view.clone());
        assert_eq!(contribution.id, view.id);
        assert_eq!(contribution.surface, ArtifactUiSurface::AdminForm);
        assert_eq!(contribution.content.0, view.content);
    }
}
